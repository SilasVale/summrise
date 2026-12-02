# Review — Exit-Durable Runs (whole-branch gate and review note)

- Workstream: Exit-Durable Runs, plan `docs/superpowers/plans/2026-12-11-next-workstream.md`, Task 8 (final).
- Branch: `feat/exit-durable-runs`; base `a7b383e1`; review HEAD `88f49f85` (T7, APPROVED 0/0/0, Info 8).
- Scope of this task: documentation only. No production source, no `Cargo.toml`/`Cargo.lock`, no tool schema, row shape or verdict change; no merge, push, deploy, canary or device step.
- Evidence is recorded as counts, exit codes, test names and command shapes. Placeholder shapes (`<id>`, `<ts>`, `<seq>`, `<pid>`, `<bounded-hex>`, `<fixture-token>`, `<short-command>`, `<long-command>`) stand in for any concrete run id, timestamp, pid, digest, token or command body; no such concrete value is reproduced here.

## 1. Whole-branch gate — serial, from the worktree root

All cargo invocations put the toolchain on `PATH`, used `--offline -j 2`, no `--release`, strictly one at a time. Full stdout/stderr is retained in `.superpowers/sdd/exit-runs-t8-*.log` (file names only; no host paths are reproduced in this note).

| # | Command (shape) | Exit | Actual output / counts |
|---|---|---|---|
| 0 | `ps -eo comm \| grep -cE '^(cargo\|rustc)$'` | n/a | **0** at gate start. Siblings appeared during the run (7 `cargo`/`rustc` observed mid-run, from this gate's own `check.sh` and other workstreams); all cargo here stayed serial with `-j 2 --offline`. |
| 1 | `scripts/check.sh` | **0** | 53 `test result: ok` lines, **0** non-ok, no `error[E…]`; ends `check: every command passed`. Includes the portable workspace `cargo test`/`fmt`/`clippy` (clippy across 14 packages, `Finished dev profile` in 57.69 s), `check-architecture`, the shell smokes, `ignored_tests_have_a_runner` (**3 passed / 0 failed / 1 ignored** in one target), and the browser-acceptance ignored test (**1 passed / 0 failed / 1097 filtered**, 119.14 s). |
| 2 | `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` | **0** | `test result: ok. 1096 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 38.59s`. |
| 3 | `cargo test --manifest-path device/Cargo.toml -p summrise-device --test runs_exit --offline -j 2` | **0** | `test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.42s` (expected 5/5). |
| 4 | `cargo fmt --manifest-path device/Cargo.toml -p summrise-device -- --check` | **0** | zero-byte output (no diff). |
| 5 | `cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets --offline -j 2 -- -D warnings` | **0** | `Finished dev profile [unoptimized] target(s) in 0.76s`, no warnings. |
| 6 | `node scripts/check-activity-contract.mjs` | **0** | `activity contract: 11 fixtures, 14 tool verbs, and production imports passed`. |
| 7 | `node --test --test-concurrency=1 scripts/*.test.mjs` | **0** | `tests 254`, `pass 254`, `fail 0`, `cancelled 0`, `skipped 0`, `todo 0`, `duration_ms 102864.871173`. |
| 8 | `git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock` | **0** | empty (zero-byte output): no dependency diff. |
| 9 | `node scripts/check-architecture.mjs` (extra, also replayed by gate 1) | **0** | `architecture: ok — 16 workspace packages, 27 workspace dependency edges, 0 upward`. |
| 10 | web typecheck (extra) | n/a | **Not run at T8 — unexecuted, not green**: no `npm --prefix device/console/web run typecheck` execution was recorded and this worktree's web dependencies were not installed/carried. Disclosed rather than claimed, and **not** a claim that no TypeScript project exists — the snapshot has `device/console/web/package.json` (with `"typecheck": "tsc --noEmit"`), `device/console/web/tsconfig.json` and `device/desktop-electron/tsconfig.json`. |

**Flakes and retries.** No command in this whole-branch run failed and no retry was required. In particular the known `device-ui-browser` Chromium teardown class did **not** occur in gate 7 (0 fail, 0 cancelled), so no second run was needed; this is an honest record of one clean run, not a claim that the class is fixed. The class is documented in `RUNS-CLOSURE.md:80` as a 3-second `Browser.close` teardown race under load that produces teardown errors, not assertion failures; inherited reviews (`review-exit-runs-t4f1.md`, `review-exit-runs-t6.md`, `review-exit-runs-t7.md`) each saw it or a sibling browser-startup timing failure in at least one full-bin attempt and cleared it on isolation/retry. No prior flake was converted into a pass and no assertion, fixture, threshold or gate command was weakened.

## 2. Task and commit table

Order verified with `git log --oneline` on the review HEAD; commits are linear, unpushed, unmerged.

| Task | Commit | Subject | Owned change |
|---|---|---|---|
| T1 | `012c6ea3` | `feat(runs): name the exit dispositions honestly` | `runs_exit.rs` (new), `mod` line in `main.rs` |
| T2 | `62599b42` | `feat(runs): record pending run acceptance in a bounded journal` | `runs_pending.rs` (new), `mod` line in `main.rs` |
| T3 | `57e8d023` | `feat(runs): persist acceptance before answering wait:false` | `Runs::with_exit`, pending open before answer |
| T4 | `bfec0840` | `feat(runs): close the pending row when a worker ends` | worker registry, single terminal close, drain seam |
| T5 | `45854c0c` | `feat(runs): drain the run loop on shutdown` | `shutdown_drain` wired after browser shutdown |
| T4-F1 | `24a129ef` | `fix(runs): refuse at the worker limit without panicking` | removed `.expect` race panic in registry-full refusal |
| T6 | `805f4104` | `fix(runs): refuse wait:false when no worker can own the child` | `spawn_worker_with<F>` seam, typed `worker_unavailable` |
| T7 | `88f49f85` | `test(runs): witness exit-durable runs on the real wire` | `tests/runs_exit.rs` (new, five real-wire witnesses) |
| T8 | this note | `docs(reviews): record the exit-durable runs gate` | this file only |

Review outcomes: T1 APPROVED (0/0/0, Info 1), T2 APPROVED (0/0/0, Info 4), T3 APPROVED (0/0/0, Info 5), T4 CHANGES REQUIRED (one Major race) → fixed by T4-F1, T5 APPROVED (0/0/1 Minor, Info 6), T4-F1 APPROVED (0/0/0, Info 6), T6 APPROVED (0/0/0, Info 5), T7 APPROVED (0/0/0, Info 8). The T4 Major and its follow-up are part of the branch history; no assertion was weakened to clear them.

## 3. The five Review Focus verdicts

These are the five spec inputs from the plan's Review Focus section; each is pinned by named tests in its owning task. Gate 2/3 above re-ran them on the whole branch; the per-task commands below are the focused reproductions recorded in the task reports/reviews.

| # | Focus input | Verdict | Named pinning tests | Focused command (shape) | Evidence |
|---|---|---|---|---|---|
| 1 | Device exits between accept and reap → durable open acceptance, shutdown closes `interrupted` with no exit code | **PASS** | T3 `an_accepted_run_is_durable_before_the_answer`; T5 `a_shutdown_deadline_kills_the_child_and_closes_the_pending_row`; T7 `an_interrupted_run_never_reads_back_as_success` | `cargo test … --bin summrise-device … <test-name>`; `cargo test … --test runs_exit …` | T3: open row read from the journal in hand at answer time; T5: `(joined, interrupted) = (0, 1)`, child gone via `/proc`; T7: real SIGTERM, close `interrupted`, `exit_code: null`, no `Succeeded`. All `ok` in gate 2/3. |
| 2 | Graceful stop longer than the drain deadline → bounded join, group killed, no hang | **PASS** | T5 `a_prompt_worker_finishes_within_the_drain_deadline` + the deadline test above; `the_shutdown_drain_at_teardown_closes_a_live_worker` | same `--bin` command, filter `shutdown_drain` / `capabilities::runs` | Prompt case `(1, 0)` well under the bound; deadline case `(0, 1)` with `wait_until_dead(<pid>, 5s)` true; one `Instant`, no unbounded wait. All `ok` in gate 2. |
| 3 | Thread creation fails under resource pressure → typed refusal, no orphan, no blocking `Completed`, no fabricated exit | **PASS** | T6 `a_worker_creation_failure_stops_the_child_and_refuses`, `a_failed_worker_spawn_is_a_typed_refusal_with_no_side_effects` | same `--bin` command, filter `worker` | Injected `io::Error` at the `thread::Builder::spawn` boundary; typed `WorkerUnavailable`, child killed and reaped, no live/status/history, one 3-key close. All `ok` in gate 2. |
| 4 | Interrupted run read after restart → `unknown`, no terminal success, no invented code, receipt/dedupe unchanged | **PASS** | T7 `an_interrupted_run_is_unknown_after_restart` | `cargo test … --test runs_exit …` | Fresh device over the same data dir: `runs.status` = `no run has that id`, `runs.get` `exit_code: null`, no success row, journal line count unchanged (zero new lines). `ok` in gate 3. |
| 5 | Hostile pending-journal bytes: torn UTF-8, oversized file, secret-shaped values, stolen id → bounded read, skipped line, no leak, no cross-run close | **PASS** | T2 `a_torn_pending_line_is_skipped`, `a_pending_row_never_carries_a_command_body_or_key`, `a_stale_id_cannot_close_another_runs_pending_row` | `cargo test … --bin summrise-device … runs_pending` | Torn line skipped with earlier row intact; oversize refused before full read; digest is bounded hex only, no marker/command/credential; stale close → `UnknownRun`, no foreign row. All 5 `runs_pending` tests `ok` in gate 2. |

Per-task focused GREEN counts (as recorded in the reports, all exit 0): T1 `runs_exit` 3/3; T2 `runs_pending` 5/5; T3 two named tests 1/1 each and `capabilities::runs` 54/54; T4 `worker_registry` 2/2, close-once 1/1, drain 1/1, `capabilities::runs` 58/58; T4-F1 forced worker-first 1/1, `capabilities::runs` 61/61; T5 `shutdown_drain` 1/1, `capabilities::runs` 60/60; T6 `worker` 11/11, `capabilities::runs` 64/64; T7 `runs_exit` 5/5. RED phases were watched failing before implementation in T1–T6 and are cited in the owning reports; T7's RED was an absent fixture, not a production regression.

## 4. Binding rulings carried into this review

### 4.1 Terminal-close ruling (T1/T2/T4)

There is exactly **one** close for an accepted run: `pending.close(&id, disposition_of(terminal))` in `Runs::finish`, executed after `finish(terminal)` and **before** `self.append(&record)`, for every terminal state including `RunState::Unknown`. The observed `terminal` is never altered or fabricated and there is no early return between the three steps; a later close returns `PendingError::UnknownRun`.

`finished` is a **record-closure disposition only** — it means a terminal live state was observed (covering `Succeeded`, `Failed`, `TimedOut`, `Signalled`, `Cancelled`). It is **never** a success claim and its close line is `{k,id,d}` only: **no exit code, no output, no verdict**. `Unknown`, `Running` and `Accepted` close `interrupted` with no exit code using the fixed honest sentence; `worker_unavailable` never implies the command started. Success stays keyed on the observed `Succeeded(_)` state / `exit_code: Some(0)` in the history, not on the close line. There is no fourth disposition and no second spelling anywhere on durable lines.

### 4.2 Drain ruling (T5)

Teardown order is canonical and unchanged: `axum::serve(...).with_graceful_shutdown(shutdown_signal()).await` → `served`; then `browser.shutdown().await`; then **exactly one** `shutdown_drain(&runs)`; then return `served`. `shutdown_drain` calls `runs.drain_workers(DRAIN_DEADLINE_MS)` with `DRAIN_DEADLINE_MS = 2000` and **one shared `Instant` deadline** polled at a bounded interval — no per-worker deadline, no unbounded wait, no second drain, no teardown reorder.

A worker that finishes inside the window is joined and counted `joined`. A worker still live at the deadline has its stored `(pid, Child)` process group killed and reaped, its pending row closed `interrupted` with **no exit code and no output**, and its join handle detached. A later `finish` close is refused (`UnknownRun`), so `interrupted` stays the last word. The only stderr output is **one counts-only line** (`joined`/`interrupted`) with no id, pid, command or path; `DrainSummary` is otherwise discarded and no decision reads it. The 2 s figure is the join bound; kill/reap adds a small OS-bounded tail, so T7 measures the live path rather than quoting exactly 2 s.

### 4.3 Refusal ruling (T6)

Both the injected spawn-failure path and the zero-cap `WorkerRegistry` path return the same typed shape: `RunsError::WorkerUnavailable` → `ToolError::Declined { kind: "worker_unavailable", message: "<tool>: <next-action sentence>", data: None }`. Never `Ok`, never an accepted id, never a blocking `Completed`, never a panic, never a fabricated exit code. The pre-existing `run_not_started` mappings for program-not-found and pending-unavailable are untouched and no assertion was weakened.

The refusal writes exactly one pending line `{k:"close", id, d:"worker_unavailable"}` — **three keys**, no exit code, no output, no request fact. `PendingLog::close` refuses an unknown/already-closed id and the caller discards its error, so the close can only apply to the row `accept` actually opened: one close for the real id, none for foreign or timestamp-window fabricated ids. "No pending close row" is read as **no stray, second or fabricated close**, never the absence of the required close.

On spawn failure the child is killed and reaped (`kill_group` + `child.wait()`), its slot emptied, and the `children` and `live` reservations removed; **no history row** is written, `runs.get` returns unknown, and there is no live/status entry, no surviving marker process and no fourth disposition. The two capture-reader handles are detached, not joined: they exit at EOF with bounded in-memory state and own no process.

### 4.4 Worker-limit ruling (T4-F1, T6, T7)

At the registry limit a `wait:false` call is a typed `WorkerUnavailable` refusal in **both** interleavings — caller-first and worker-first — never `Ok`, never an accepted id, never a panic. T4-F1 removed the `.expect("the worker never started")` race on the shared `StartedRun` slot: ownership is decided once by `take()`; caller-first kills/reaps and empties the child slot, worker-first skips the child work the worker already owns; in both arms the caller attempts the refusal close, removes `children`/`live` and returns `Err`. No orphan, no second close, no fabricated id. The worker-first interleaving is forced deterministically through a shared-lock happens-before chain, not a probabilistic sleep.

## 5. Mandatory T8 disclosures

**(a) Worker-first disposition nuance.** In the registry-full worker-first interleaving, the persisted durable close can be **either `finished` or `worker_unavailable`**, depending on which thread acquires the pending lock first: the worker's honest `finished` if it closed first (the forced test observes this sub-ordering), otherwise the refusal's `worker_unavailable`. There is exactly **one line either way**. The API call returns typed `WorkerUnavailable` in both cases. Do not rewrite the other line (a second close is `UnknownRun` and would break one-close) and do not treat an honest `finished` close from a worker that genuinely ran as fabricated success. Caller-first is handled structurally by the same branch but is not separately forced (forcing it would need a production seam; a natural-race test would be probabilistic).

**(b) Drain-count Minor (inherited, not introduced here).** A worker writes its `finished` close and drops its child slot **before** it unregisters its join handle. A drain landing in that narrow window sees a non-finished handle, waits to the deadline, finds no `(pid, Child)`, closes `interrupted` (refused as `UnknownRun`) and still increments `summary.interrupted`. The **journal's last word stays the worker's correct `finished` line** — no fabricated state, no exit code, no double close — but the stderr count can call a prompt-finished run `interrupted`. `DrainSummary` is a discarded best-effort diagnostic and no decision reads it, so this is Minor and non-blocking; it is disclosed, not hidden, and not "fixed" by weakening a test.

## 6. Real-wire witnesses (T7)

Five `#[cfg(unix)]` integration tests drive the **real binary** (`CARGO_BIN_EXE_summrise-device`) over a loopback streamable-HTTP MCP connection and read the on-disk journal directly; no mock, router stub or loopback substitute for the binary, no instrumentation left in the committed file, no concrete run ids/pids/tokens embedded. All five are `ok` in gate 3.

1. **Accepted durable before the answer** (`an_accepted_run_is_durable_before_the_answer_on_the_wire`): answer is `accepted:true`, `state:"accepted"`, with `exit_code`/`output` absent; the journal already holds exactly one `open` row with **four keys** (`k`, `id`, `at`, `digest`), `at > 0`, a bounded lowercase-hex digest and **no command body**.
2. **Interrupted never success** (`an_interrupted_run_never_reads_back_as_success`): a real SIGTERM drains a live long-running child; the close is one `interrupted` line with three keys and no exit code; a fresh device's `runs.get` shows `exit_code: null` (explicitly **not `0`**) and `runs.status` has no `succeeded`.
3. **Unknown after restart** (`an_interrupted_run_is_unknown_after_restart`): a fresh device over the same data dir adds **zero journal lines** and invents no terminal row; `runs.status` = `no run has that id`, `runs.get` `exit_code: null`, `runs.list` has no success row. The receipt/dedupe and end-line verdict contracts of the in-flight workstreams are untouched.
4. **Real SIGTERM / no orphan** (`a_real_device_sigterm_leaves_no_orphan_and_closes_the_pending_row`): the child records its own `<pid>` before blocking and is proven alive pre-stop; exactly one SIGTERM is sent; the device exits cleanly, `wait_until_dead(<pid>, 5s)` is true (**no orphan**), and the row closes `interrupted` with no exit code.
5. **Worker-limit refusal** (`a_worker_limit_refusal_has_no_accepted_answer_no_side_effects_and_one_close`): 64 real `wait:false` calls pin the production cap; the **65th at cap 64** is a typed refusal with **no accepted answer, no id or marker echoed**, and exactly one new **three-key `worker_unavailable` close** for the real id. No marker process exists before or after the drain, no fabricated-window-id facts exist, `runs.get` has no success row, `runs.list` has no refused/fabricated success row after restart. No fabricated-window facts and no marker before/after drain are asserted, not assumed.

Scope substitutions are carried, not rewritten: `drain_workers(200)` is exercised through the real SIGTERM teardown's one bounded `Instant` (2000 ms) because this package has no library target; the cap of 64 is coupled to the production constant and the setup is load-sensitive; the whole file is `#[cfg(unix)]`.

## 7. `unexecuted` — explicitly not claimed

- Windows-native job-object / native-service shutdown (all process tests are `#[cfg(unix)]` on this Linux build host).
- Installed-device acceptance (the real binary here is a locally built test binary, not an installed device).
- Native helper, canary / Task 8 device acceptance, hosted / multi-user paths.
- Every merge, push, deploy, device upgrade, release build or production edit.
- No `fsync` and **no power-loss / crash-atomicity claim**: `open`/`close` flush with `File::flush` only, with no directory fsync after rotation. Durability means process exit / restart.
- The pending journal is a **bounded** recent-acceptance ledger (one rotated generation, 8 MiB cap): facts older than one rotation are discarded by design; `runs.jsonl`/`runs.1.jsonl` remain the durable record. `open_ids()`/`disposition_of()` swallow read errors, so an empty/`None` result is not proof of absence — the witnesses read the journal text directly.

## 8. Carry-forwards (unchanged by Exit-Durable Runs)

The limitations in `RUNS-CLOSURE.md:68-73` are **unchanged** and are **not discharged** by this workstream:

- **512-row / 64-entry residuals unchanged.** Restart-safe Runs replaces the boot-scoped 64-entry dedupe with a 512-row durable ledger, but its detached-worker/orphan-child and thread-fallback limitations remain unchanged; this branch adds no worker join or dedupe persistence. A lost-response retry after a restart can still spawn a second process and a key replayed after eviction can create a new run.
- **Detached-worker / orphan child and thread fallback** (the mandatory `accepted`-is-not-exit-durable wording at `RUNS-CLOSURE.md:69-73`) remain verbatim and unresolved. `wait:false` answers before the child finishes; the child is owned by a detached worker that device shutdown does not join; on Linux it may be reparented as an orphan, on Windows it is not killed by device exit; a thread-creation fallback can still make `wait:false` block. Exit-Durable Runs bounds the graceful shutdown and records an honest close — it does **not** join workers or install a child supervisor, and does not remove this obligation.
- These **must reach any hosted rollout and client-facing text before new-user paths open**. No hosted deployment is authorized or performed here.
- The durable dedupe ledger and end-line verdicts of the in-flight workstreams (Restart-safe Runs, Console Run Recovery, Honest Journal Rows, Verifiable Receipts) are **unchanged** by this branch: no dedupe row, receipt, `ok`/`error_kind`/`outcome` verdict or audit end line was edited.
- The inherited worker-first disposition nuance (§5a) and drain-count Minor (§5b) carry forward to any future supervisor/rollout work.

## 9. Honesty statement and ownership

An `accepted` answer is **not** exit-durable: it proves only that the device opened a bounded pending row before answering. An `interrupted` or `worker_unavailable` close, and an honest `exit_code: null` / `no run has that id` read-back, carry **no exit code** and are **not** claims that the command succeeded — and `finished` is not a success claim either. An honest journal row proves only what the device actually asserted at that point; it is not a claim about an unobserved outcome or about power-loss durability.

**Client-facing limitation wording before hosted rollout remains owned by the separate Console Run Recovery obligation** (`RUNS-CLOSURE.md:84-86`) and is **not claimed here**. This note records gate evidence and carry-forward limitations only; it does not authorize integration, a canary, a device upgrade or a hosted release.
