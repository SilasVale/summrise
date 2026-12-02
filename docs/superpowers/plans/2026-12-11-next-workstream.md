# Exit-Durable Runs — Supervisor-Owned Workers and an Honest Shutdown Implementation Plan

> **STATUS — CLOSED (documentation closeout).** Code-complete; final review **APPROVED** at TRUE FINAL HEAD `204c5372` (pre-workstream base `a7b383e1`); **GATE COMPLETE** (all 10 recorded gates clean, 0 failures / 0 retries at `3812aa32`, code byte-identical at `204c5372`). Branch `feat/exit-durable-runs` is **unpushed and unmerged** — **do NOT merge, push, deploy, perform a device/canary step, or open hosted paths** under this workstream. Authoritative verdict and disclosures: `.superpowers/sdd/final-review-exit.md`; gate evidence and carry-forwards: the committed note `docs/superpowers/reviews/2026-12-11-exit-durable-runs.md` (on the `exit-durable-runs` feature worktree/branch, not this main-worktree checkout); closeout: `.superpowers/sdd/EXIT-DURABLE-CLOSURE.md`. `RUNS-CLOSURE.md:68-73,84-86` carry-forwards remain **OWED** for hosted rollout **and** client-facing text (client half now in the 2026-12-13 client-run-limits workstream); this workstream does not discharge them.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the last named M2 reliability defect in `runs`: an accepted (`wait: false`) run whose device exits before the worker reaps it must leave a durable fact of acceptance and an honest `interrupted` record, its child must be stopped and reaped at shutdown, and a worker that cannot be created must be a typed refusal — never an orphan process, a lost audit row, or an invented exit code or success.

**Architecture:** Add two device-local, additive modules beside `runs_live.rs`: a pure `runs_exit.rs` (closed disposition vocabulary and honest wording, no I/O/clock) and a bounded, append-only `runs_pending.rs` (a pending-run journal that records acceptance before the wire answer and closes it with the observed disposition on finish, rotation and UTF-8-boundary safe, no output bodies). `Runs` gains a `WorkerRegistry` and a `PendingLog` behind its existing `Arc`-shared `with_live` seam; `exec_with_key` registers the worker and refuses on worker-creation failure; `finish` closes the pending row at its single terminal seam; `http.rs::serve` drains workers with a bounded deadline on graceful shutdown and closes any still-open row as `interrupted`. The durable `runs.jsonl` row shape, the receipt verifier, the MCP tool surface, the dedupe log and every in-flight end-line/console contract are untouched.

**Tech Stack:** Rust 2021 in `summrise-device` (existing `serde`, `serde_json`, `std::thread`, `nix` already used in the crate's `#[cfg(test)]` code); no new crate, no `Cargo.toml`/`Cargo.lock` change, no Node surface.

**Spec:**
- `.superpowers/sdd/RUNS-CLOSURE.md:69-71` — the APPROVED final review's **mandatory wording**: "Task 4 accepted runs are boot-scoped, not exit-durable … If the device exits between accept and reap, the terminal live state and the durable `runs.jsonl` row are **not guaranteed** to be written … on Linux the child is reparented to init and may outlive the device as an orphan … no join-on-shutdown or child-supervisor/reaper-ownership path exists in Tasks 1–8."
- `.superpowers/sdd/RUNS-CLOSURE.md:73` — thread-creation fallback "can make `wait:false` block under resource pressure".
- `.superpowers/sdd/RUNS-CLOSURE.md:84-86` — explicit **pre-hosted-rollout obligation** to carry both limitations into client-facing text before new-user paths open.
- `docs/superpowers/plans/2026-12-06-next-workstream.md:467-469` — Restart-safe Runs' final note records these two limitations as **unchanged** and still owed; it adds a durable dedupe ledger, not a supervisor.
- `docs/superpowers/plans/2026-12-08-next-workstream.md:526` — Console Run Recovery likewise records the orphan-child/thread-fallback limitations as **carry-forward**, not fixed there.
- `docs/superpowers/plans/2026-11-23-user-first-product-roadmap.md:21,79-83` — "撤销阻止后续访问；运行中的程序与已经发生的写入有独立处理语义"; reliability work package must be proved before new-user paths open.
- `docs/superpowers/specs/2026-11-23-user-first-product-direction.md:77` — "已接受或已运行任务需单独显示状态和可用的停止操作，不能承诺自动撤销已发生的写入".
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:18-19,47` — priority 2: disconnect recovery, audit continuity, data integrity; priority 1 boundary safety.
- `docs/PRODUCT.md:41-45,61-65` — the Record noun's failure is "an action nobody can attribute"; pillar 3 is "record and brake — handing it over stays reversible".

## Workstream choice and evidence

**Picked: exit-durable accepted runs (device-side supervisor + durable acceptance).** This is the only unaddressed item on the M2 reliability list that is a review-named defect, is not operator-gated, and is fully verifiable on this Linux host.

- **Not candidates:** the eight APPROVED-but-unpushed branch lines (Kiln V1/V1.1, Panel Stage 3/4, Helper H1, console local trust, Recoverable Runs, Verifiable Receipts) and the five in-flight workstreams (Verifiable Receipts T8-F1, Restart-safe Runs T3+, Honest Journal Rows T2+, Console Run Recovery T4–T9, Shell-Free Work Contexts T1+). Their closeouts reconcile residuals to either an operator action or a ruling; canary/Task 8 device acceptance, hosted deploy and Windows-native supervision are **OPERATOR-GATED** (`2026-12-02-integration-readiness.md:7-9,168`). No merge, push, deploy, canary or device step appears here.
- **Genuinely open, narrowly.** Restart-safe Runs replaces the boot-scoped 64-entry dedupe with a 512-row durable ledger but its own final note says the detached-worker/orphan-child and thread-fallback limitations are **unchanged** (`2026-12-06-next-workstream.md:467-469`); Console Run Recovery says the same (`2026-12-08-next-workstream.md:526`). Its Tasks 1–8 never join a worker or write a durable row before the wire answer (`runs.rs:766-805`). No `WorkerRegistry`, `PendingLog`, `drain_workers` or `runs_exit` symbol exists at the base commit (verified by `git grep`).
- **Real value, not infrastructure for its own sake.** Today a client that got `{state:"accepted", id}` can lose both the run and its record when the device stops; the child keeps running with nobody owning it. After this workstream the client can always find a durable acceptance, an honest `interrupted` disposition with **no exit code**, and a stopped child — the "hand it over and take it back" promise in `PRODUCT.md:61-65`.
- **Honest by construction.** A pending row records only acceptance facts; a shutdown close records `interrupted`, never `succeeded(0)`. A graceful stop joins workers within a bound; an abrupt kill stays unprovable and is reported `unexecuted`, never green. Windows job-object/process-group behaviour is unchanged and stays `unexecuted` on this Linux host.

## Dependency and execution precondition

Written against **`feat/recoverable-runs` TRUE FINAL HEAD `a7b383e1678229bd0dec76896994e66974d796d8`** (code/gate head `ae8934e3`; production code identical) — the same base the Restart-safe Runs, Honest Journal Rows and Console Run Recovery plans use, and the first commit that has `runs.exec {wait:false}`. Create a fresh worktree with `superpowers:using-git-worktrees`:

```
git -C /home/zss/summrise-product worktree add \
  /home/zss/summrise-product/.superpowers/worktrees/exit-durable-runs \
  -b feat/exit-durable-runs a7b383e1678229bd0dec76896994e66974d796d8
```

Do **not** touch `.superpowers/worktrees/{recoverable-runs,restart-safe-runs,honest-journal-rows,console-run-recovery,verifiable-receipts,console-trust,panel-stage3,panel-stage4}` or any `helper-*`/`kiln-*` worktree, and do not use the dirty main worktree. If an in-flight branch lands on `main`, rebase: the expected overlap is text-only in `device/device/src/capabilities/runs.rs`, `device/device/src/http.rs` and `device/device/src/mcp.rs` (Restart-safe Runs edits the same `Runs` seams, Honest Journal Rows the end-line facts); no semantic conflict is expected. **No merge, push, deploy, device upgrade, canary/Task 8 or hosted step in this workstream.**

Shared host discipline: before each cargo block require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; `export PATH=/home/zss/.cargo/bin:$PATH`; always `--offline -j 2`, never `--release`; run with `--manifest-path device/Cargo.toml` from the worktree root; Node with `--test-concurrency=1`. No command output, pid, path, token, key, seed, command body or output preview becomes an evidence file. Every Windows-native, installed-device, native-helper, canary, hosted and accepted-device case stays `unexecuted`, never green.

## Global Constraints

- Additive only: no new MCP tool, no change to the 56/57-tool catalogue, registry, `runs.jsonl` row shape, `runs.1.jsonl` rotation rule, receipt envelope/verifier, dedupe ledger, end-line verdict vocabulary, audit sentence table or console surface.
- No new dependency and no `Cargo.toml`/`Cargo.lock` change.
- `runs_exit.rs` is pure: no file, clock, process or global state; the only vocabulary is `Finished | Interrupted | WorkerUnavailable`, with `as_str()` → `finished|interrupted|worker_unavailable` and a sentence that never says "success", "exit 0" or "completed".
- The pending journal is `<data>/runs.pending.jsonl`, append-only, capped at 8 MiB with rotation to `runs.pending.1.jsonl`; one open line per accepted id and one close line per terminal disposition; read-back takes the last line per id. A torn line, invalid UTF-8 or a line cut mid-codepoint is skipped, never decoded into a fact. No output body, command text, env value, credential or idempotency key is ever stored — only the run id and bounded request facts already present in `runs.jsonl`.
- The open line is written **before** `ExecOutcome::Accepted` is returned. If it cannot be written, the child's process group is killed and reaped and the call returns a typed refusal; no `accepted` answer exists without a durable fact.
- `finish` is still the single terminal seam. Every disposition, including `RunState::Unknown`, closes the pending row; no early return may leave it open after a terminal live state.
- Shutdown drain is bounded by a named constant (`DRAIN_DEADLINE_MS`) and joins workers, not processes it does not own. On deadline expiry it kills the child process group and closes the row `interrupted`; it never writes an exit code and never waits unbounded.
- On worker-thread-creation failure the child is killed, reaped and closed `worker_unavailable`, and the client gets a typed refusal — never a silently blocking `Completed` answer.
- Refusal kinds stay in the closed `RunsError` vocabulary; new variants carry no host path, pid, key or body. `unknown`/`interrupted` is never rendered as `succeeded`, empty or stopped.
- Linux tests are real `std::process`/signal tests on this build host; Windows job-object/native-service shutdown remains `unexecuted` and is described, not claimed.

## Review Focus

These five inputs are what the spec implies but the current happy path never exercises. Each line is pinned by a named test in its owning task.

- A device exits between accept and reap → a durable open acceptance exists and the shutdown closes it `interrupted` with no exit code → T3 `an_accepted_run_is_durable_before_the_answer`, T5 `a_shutdown_deadline_kills_the_child_and_closes_the_pending_row`, T7 `an_interrupted_run_never_reads_back_as_success`.
- A graceful stop takes longer than the drain deadline → bounded join, child group killed, no hang → T5 `a_prompt_worker_finishes_within_the_drain_deadline` and the deadline test above.
- Thread creation fails under resource pressure → typed refusal, no orphan child, no blocking `Completed`, no fabricated exit → T6 `a_worker_creation_failure_stops_the_child_and_refuses`.
- An interrupted run is read after a restart → `unknown`, no terminal success, no invented code, and the receipt/dedupe surfaces are unchanged → T7 `an_interrupted_run_is_unknown_after_restart`.
- Hostile pending-journal bytes: torn UTF-8, oversized file, secret-shaped values or a stolen id → bounded read, skipped line, no leak, no cross-run close → T2 `a_torn_pending_line_is_skipped`, `a_pending_row_never_carries_a_command_body_or_key`, `a_stale_id_cannot_close_another_runs_pending_row`.

---

## File Structure

- **Create `device/device/src/runs_exit.rs`** — pure disposition value, closed strings and honest sentences (T1).
- **Create `device/device/src/runs_pending.rs`** — bounded append-only pending journal and its fixture tests (T2).
- **Modify `device/device/src/main.rs:44`** — `mod runs_exit; mod runs_pending;` declarations only (T1/T2).
- **Modify `device/device/src/capabilities/runs.rs`** — `Runs` fields (`:417-430`), new `Runs::with_exit` seam beside `with_live` (`:475`), `accept` (`:534`), `finish` (`:654`), `exec_with_key` (`:766-805`), `RunsError` (`:300-400`), and a private `WorkerRegistry` (T3–T6). `with_live` keeps its exact four-argument signature so every existing and in-flight test still compiles.
- **Modify `device/device/src/mcp.rs:304-360`** — `service_with_terminal` returns the `Arc<runs::Runs>` beside its existing three registries so the run loop can drain it (T5).
- **Modify `device/device/src/http.rs:153,358-416`** — thread the returned `runs` handle through `router_with` and call `runs.drain_workers(DRAIN_DEADLINE_MS)` immediately after `browser.shutdown().await` and before `served` (T5).
- **Create `device/device/tests/runs_exit.rs`** — real-MCP-wire + real-process witnesses (T7).
- **Create `docs/superpowers/reviews/2026-12-11-exit-durable-runs.md`** — gate evidence, carry-forward limitations and `unexecuted` list (T8).

---

### Task 1: Pure exit-disposition contract

**Files:**
- Create: `device/device/src/runs_exit.rs`
- Modify: `device/device/src/main.rs:44` (add the `mod runs_exit;` declaration)

**Interfaces:**
- Consumes: nothing (pure module).
- Produces: `pub(crate) enum ExitDisposition { Finished, Interrupted, WorkerUnavailable }` with `pub(crate) fn as_str(self) -> &'static str` → `finished|interrupted|worker_unavailable`; `pub(crate) fn interrupted_sentence() -> &'static str`; `pub(crate) fn worker_unavailable_sentence() -> &'static str`; `pub(crate) fn disposition_of(state: crate::runs_live::RunState) -> ExitDisposition` mapping terminal states to `Finished` and everything else (including `Unknown`/`Running`) to `Interrupted`.

- [ ] **Step 1: Write the failing test**

In `runs_exit.rs`'s `#[cfg(test)] mod tests`, add `an_interrupted_disposition_never_claims_success` and `every_disposition_has_one_closed_spelling`. Assert the three strings are exactly `finished|interrupted|worker_unavailable`, that `disposition_of(RunState::Unknown)` and `disposition_of(RunState::Running)` are `Interrupted`, that `disposition_of(RunState::Succeeded(0))` is `Finished`, and that neither interrupted sentence contains `success`, `succeeded`, `exit 0` or `completed`.

- [ ] **Step 2: Run the test to verify it fails**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_exit`
Expected: compile error — `runs_exit` module and `ExitDisposition` do not exist.

- [ ] **Step 3: Implement the contract**

Define the enum, `as_str`, the two sentences and `disposition_of` exactly as in Interfaces. No `std::fs`, `std::time`, `std::process`, `OnceLock`, `eprintln!` or `serde` in this file; a `#[test]` that greps the file for those tokens may be added to keep it pure.

- [ ] **Step 4: Run the test to verify it passes**

Run: same command as Step 2.
Expected: 2 tests `ok`; `cargo test ... --bin summrise-device --offline -j 2` still green.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/runs_exit.rs device/device/src/main.rs
git commit -m "feat(runs): add pure exit-disposition contract"
```

---

### Task 2: Bounded durable pending journal

**Files:**
- Create: `device/device/src/runs_pending.rs`
- Modify: `device/device/src/main.rs:44` (add `mod runs_pending;`)

**Interfaces:**
- Consumes: `ExitDisposition`/`as_str` from Task 1.
- Produces: `pub(crate) struct PendingFact { pub id: String, pub started_at_ms: u64, pub request_digest: String }` (a bounded hex digest of the canonical accepted request, never the request itself); `pub(crate) struct PendingLog { … }` with `new(data: &Path) -> PendingLog`, `open(&self, fact: &PendingFact) -> Result<(), PendingError>`, `close(&self, id: &str, disposition: ExitDisposition) -> Result<(), PendingError>`, `open_ids(&self) -> Vec<String>` and `disposition_of(&self, id: &str) -> Option<ExitDisposition>`; `pub(crate) enum PendingError { Io, TooLarge, InvalidId, UnknownRun }`. Constants `PENDING_FILE`, `ROTATED_PENDING_FILE`, `PENDING_MAX_BYTES = 8 * 1024 * 1024`, `PENDING_MAX_ID_BYTES = 128`. Two JSON line kinds only: `{"k":"open","id":…,"at":…,"digest":…}` and `{"k":"close","id":…,"d":"finished|interrupted|worker_unavailable"}`.

- [ ] **Step 1: Write the failing tests**

Add `a_torn_pending_line_is_skipped`, `a_pending_row_never_carries_a_command_body_or_key`, `a_stale_id_cannot_close_another_runs_pending_row`, `an_oversized_pending_file_is_refused_not_read_whole`, and `a_close_after_open_is_the_last_word`. Use a private `tempdir` fixture and a small `PENDING_MAX_BYTES` override seam. Assert an invalid UTF-8 tail or a truncated final JSON line is skipped; that no serialized line contains a seeded marker string or a command body; that `close("run-other", …)` yields `PendingError::UnknownRun`; and that `open_ids()` is empty after a matching `close` while `disposition_of` returns the last disposition.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_pending`
Expected: compile error — `runs_pending` module and `PendingLog` do not exist.

- [ ] **Step 3: Implement the journal**

One `Arc<Mutex<()>>`-style internal lock (the `Runs` clone must share the same log), append-only `OpenOptions`, rotation at `PENDING_MAX_BYTES` mirroring `capabilities/runs.rs::rotate` and `read_capped` (`:1185,:1155`), UTF-8-boundary-safe tail reading, and an id shape check (`run-<digits>-<digits>`) before any write. `open` refuses a duplicate live id; `close` refuses an id with no open line. `Debug` on every type prints no request or digest body.

- [ ] **Step 4: Run the tests to verify they pass**

Run: same command as Step 2; then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` (no regression).
Expected: 5 named tests `ok`; full bin suite green.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/runs_pending.rs device/device/src/main.rs
git commit -m "feat(runs): add bounded durable pending-run journal"
```

---

### Task 3: Record acceptance before the answer

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:417-430,475-520,534-652,300-400`

**Interfaces:**
- Consumes: `PendingLog`, `PendingFact`, `PendingError` (T2); existing `accept`/`StartedRun` (`:433-455`) and `ExecOutcome` (`:209`).
- Produces: `pub(crate) fn with_exit(data: &Path, files_root: &Path, limits: Limits, live: Arc<LiveRuns>, pending: Arc<PendingLog>) -> Runs`; existing `with_live` delegates with a fresh `PendingLog`. `RunsError` gains `PendingUnavailable` and `WorkerUnavailable`, both with next-action messages and no path/pid. `accept` opens the pending row after the child spawns and before returning `AcceptDecision::Started`; on an open failure it calls `kill_group(pid, &mut child)`, reaps with `child.wait()`, removes the live reservation and returns `RunsError::PendingUnavailable`.

- [ ] **Step 1: Write the failing test**

In the `runs` test module (fixture `fixture_with_live` at `:2733`), add `an_accepted_run_is_durable_before_the_answer`: call `exec_with_key` with `wait: Some(false)` on a long-running argv command, assert the answer is `Accepted`, then read the fixture's pending journal directly and assert exactly one open line for the returned id with a bounded digest and no command body. Add `a_failed_pending_write_starts_no_surviving_child` by injecting a read-only data dir; assert a typed refusal, no open row and no live run.

- [ ] **Step 2: Run the test to verify it fails**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 an_accepted_run_is_durable_before_the_answer`
Expected: FAIL — no pending journal is written by `accept`.

- [ ] **Step 3: Implement the seam**

Add `pending: Arc<PendingLog>` to `Runs`, the `with_exit` constructor and the delegation from `with_live`. In `accept`, after `let pid = child.id();` and the capture-thread starts, compute the canonical-request digest with `sha2`-free bounded hex encoding of the already-built `canonical_request` (reuse the crate's existing hex helper), call `pending.open(&fact)`, and apply the kill/reap/remove/refusal path on error. No other `accept` behaviour changes.

- [ ] **Step 4: Run the test to verify it passes**

Run: the Step 2 command; then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` (all existing boot-scoped and idempotency witnesses remain green).
Expected: both named tests `ok`; no existing test changed.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/runs.rs
git commit -m "feat(runs): persist acceptance before answering wait:false"
```

---

### Task 4: Worker registry and one terminal close

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:417-430,654-765`

**Interfaces:**
- Consumes: `PendingLog::close` (T2), `ExitDisposition::disposition_of` (T1), `StartedRun` (`:443`).
- Produces: a private `WorkerRegistry` holding `Arc<Mutex<HashMap<String, thread::JoinHandle<()>>>>` plus a `max_workers: usize` bound; `Runs::drain_workers(&self, deadline_ms: u64) -> DrainSummary` with `pub(crate) struct DrainSummary { pub joined: usize, pub interrupted: usize }`; `finish` calls `pending.close(&id, disposition_of(terminal))` at the existing `finish` seam (`:740-759`) for **every** terminal state, before constructing `ExecResult`.

- [ ] **Step 1: Write the failing tests**

Add `a_finished_worker_closes_its_pending_row_once` and `the_worker_registry_never_holds_an_ended_run`. Assert that after a `wait:false` run finishes, `disposition_of(id)` is `finished`, `drain_workers(200)` returns `joined=0`, and a second `close` is refused. Add a pure bound test with five short workers and `max_workers = 2` asserting refusal after two live slots.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 worker_registry`
Expected: FAIL — `WorkerRegistry`/`drain_workers` absent and no pending close in `finish`.

- [ ] **Step 3: Implement the registry and close seam**

Add `workers: Arc<WorkerRegistry>` to `Runs` through `with_exit` (T3); `register(id, handle)` and `take_all()`/`take(id)` methods. In `finish`, after `finish(terminal)` and before `self.append(&record)`, call `let _ = self.pending.close(&id, disposition_of(terminal));` — never change the observed `terminal` and never fabricate one for the close. `drain_workers` takes registered handles, joins each within a bounded total deadline, and for any still-live run kills its group through a stored `(pid, child)` seam and closes the row `interrupted`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: the Step 2 command; then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` and `... --bin summrise-device --offline -j 2 runs_pending`.
Expected: named tests `ok`; no existing acceptance/timeouts/idempotency test regressed.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/runs.rs
git commit -m "feat(runs): track accepted workers and close pending rows at finish"
```

---

### Task 5: Bounded shutdown drain on the run loop

**Files:**
- Modify: `device/device/src/mcp.rs:304-360`; `device/device/src/http.rs:129-165,358-416`

**Interfaces:**
- Consumes: `Runs::drain_workers` (T4); existing `service_with_terminal` (`:304`), `router_with` (`:129`), `serve` (`:358`).
- Produces: `service_with_terminal` returns a fourth value `Arc<capabilities::runs::Runs>`; `router_with` returns it as a fourth tuple element; `serve` calls `runs.drain_workers(DRAIN_DEADLINE_MS)` immediately after `browser.shutdown().await` (`:415`) and before `served`, recording the `DrainSummary` only in a one-line `eprintln!` of counts (no id, pid or path). Constant `DRAIN_DEADLINE_MS = 2_000`.

- [ ] **Step 1: Write the failing tests**

In `device/device/src/capabilities/runs.rs` tests add `a_prompt_worker_finishes_within_the_drain_deadline` and `a_shutdown_deadline_kills_the_child_and_closes_the_pending_row`: accept `wait:false` on a long argv command, call `drain_workers(200)`, assert the child pid is gone (reuse the existing `wait_until_dead` helper at `:1415`), `disposition_of(id) == Interrupted`, and that the interrupted line carries no exit code. Also add a compile-time witness in `http.rs` tests that `serve`'s teardown block calls the drain seam (assert via the returned summary in an injected teardown fixture, not a source string).

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 shutdown_drain`
Expected: FAIL — no drain call on the run-loop teardown.

- [ ] **Step 3: Implement the teardown**

Thread the `Arc<Runs>` returned by `service_with_terminal` through `router_with` into `serve`; the one production caller `serve` owns it. Insert the drain call at `http.rs:415-416`. Update the single existing `service_with_terminal` test call site in `capabilities/terminal.rs:3327` to bind the fourth value with `_`. No change to `shutdown_signal`, the watchdog or browser ownership.

- [ ] **Step 4: Run the tests to verify they pass**

Run: the Step 2 command; then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` and `cargo fmt --manifest-path device/Cargo.toml -p summrise-device -- --check`.
Expected: named tests `ok`; whole bin suite green; fmt clean.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/runs.rs device/device/src/http.rs device/device/src/mcp.rs device/device/src/capabilities/terminal.rs
git commit -m "feat(runs): drain accepted workers at device shutdown"
```

---

### Task 6: Worker-creation failure is a typed refusal

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:766-805`

**Interfaces:**
- Consumes: `RunsError::WorkerUnavailable` (T3), `pending.close` (T4), `kill_group` (`:964`).
- Produces: `exec_with_key`'s `Started(started)` non-wait branch returns `Err(RunsError::WorkerUnavailable)` on `thread::Builder::spawn` failure after killing and reaping the child and closing the pending row `worker_unavailable`; the synchronous-`Completed` fallback is removed. No `accepted` answer exists without a live worker.

- [ ] **Step 1: Write the failing test**

Add `a_worker_creation_failure_stops_the_child_and_refuses`: inject a worker-spawn seam (a private `spawn_worker_with<F>` generic exactly as the Kiln B2 test seam pattern at `2026-12-02-next-workstream.md:140-154`) whose injected closure returns an error; assert the typed refusal, that the child pid is gone, that `disposition_of(id)` is `worker_unavailable`, that the message names a next action, and that the answer is not `Completed` and carries no exit code.

- [ ] **Step 2: Run the test to verify it fails**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 worker_creation_failure`
Expected: FAIL — the current fallback returns `Completed` and no refusal exists.

- [ ] **Step 3: Implement the refusal**

Split the `spawn` call into the injectable `spawn_worker_with<F>` seam with `exec_with_key` delegating with the real builder. On `Err`, take the `StartedRun` from the slot, `kill_group(pid, &mut child)`, `let _ = child.wait()`, `let _ = self.pending.close(&id, ExitDisposition::WorkerUnavailable)`, remove the live reservation, and return the typed error. Production behaviour on success is byte-identical.

- [ ] **Step 4: Run the test to verify it passes**

Run: the Step 2 command; then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs`.
Expected: named test `ok`; all existing accept/replay/timeout witnesses green.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/runs.rs
git commit -m "fix(runs): refuse wait:false when no worker can own the child"
```

---

### Task 7: Real-wire and real-process honesty witnesses

**Files:**
- Create: `device/device/tests/runs_exit.rs`
- No production source file is modified by this task.

**Interfaces:**
- Consumes: the loopback MCP fixture pattern from `capabilities/runs.rs:2733-2870` and `mcp.rs:6854`; the base crate's `nix` signal helper pattern from `main.rs:1436-1472`.
- Produces: four integration tests named `an_accepted_run_is_durable_before_the_answer_on_the_wire`, `an_interrupted_run_never_reads_back_as_success`, `an_interrupted_run_is_unknown_after_restart`, `a_real_device_sigterm_leaves_no_orphan_and_closes_the_pending_row`.

- [ ] **Step 1: Write the failing tests**

`an_accepted_run_is_durable_before_the_answer_on_the_wire`: loopback `runs.exec {wait:false}` → assert `accepted`, then assert an open pending line exists. `an_interrupted_run_never_reads_back_as_success`: after `drain_workers(200)` on a long run, `runs.get(id)` must not report `exit_code: Some(0)` and `runs.status(id, 0)` must not report `Succeeded`; the pending line says `interrupted`. `an_interrupted_run_is_unknown_after_restart`: construct a fresh `Runs` over the same data dir and assert no fabricated terminal state is produced (the dedupe/restart contract is owned by Restart-safe Runs and is not changed here). `a_real_device_sigterm_leaves_no_orphan_and_closes_the_pending_row`: spawn `env!("CARGO_BIN_EXE_summrise-device")` with a fixture data dir, issue one accepted long run over loopback, send SIGTERM with `nix::sys::signal::kill`, wait for exit, assert the child pid is gone and the pending row is `interrupted` with no exit code. Skip this last test on non-Unix with an explicit `#[cfg(unix)]`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --test runs_exit --offline -j 2`
Expected: FAIL — the test target and the pending facts do not exist.

- [ ] **Step 3: Implement the witnesses**

Add only the fixture glue (data dir, loopback call helper, bounded waits) needed to make the four assertions run against the production seams. No production code change; no weakening of a timeout into a pass.

- [ ] **Step 4: Run the tests to verify they pass**

Run: the Step 2 command; then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` and `node scripts/check-activity-contract.mjs`.
Expected: four tests `ok` on Linux; the existing run and activity contracts unchanged.

- [ ] **Step 5: Commit**

```bash
git add device/device/tests/runs_exit.rs
git commit -m "test(runs): prove durable acceptance and honest shutdown on the wire"
```

---

### Task 8: Whole-branch gate, parity and review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-11-exit-durable-runs.md`

**Interfaces:**
- Consumes: all seven tasks' committed seams and named tests.
- Produces: a durable review note with per-task evidence, the five Review Focus verdicts, the `unexecuted` list and the carry-forward rulings.

- [ ] **Step 1: Run the whole-branch gate serially**

```bash
export PATH=/home/zss/.cargo/bin:$PATH
cd <worktree-root>
[ "$(ps -eo comm | grep -cE '^(cargo|rustc)$')" = 0 ]
scripts/check.sh
cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --test runs_exit --offline -j 2
cargo fmt --manifest-path device/Cargo.toml -p summrise-device -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets --offline -j 2 -- -D warnings
node scripts/check-activity-contract.mjs
node --test --test-concurrency=1 scripts/*.test.mjs
git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock   # expected: empty
```

Expected: every command exit 0; no `FAILED`; no dependency diff; no file written outside a temp dir or the review note.

- [ ] **Step 2: Write the review note**

Record each gate's actual output, counts and the five Review Focus verdicts with their named tests. State explicitly: (a) the pending journal closes `interrupted`/`worker_unavailable` with **no exit code** and is not a claim the command succeeded; (b) the durable dedupe ledger and end-line verdicts of the in-flight workstreams are unchanged; (c) client-facing limitation wording before hosted rollout remains owned by Console Run Recovery and is **not** claimed here (`RUNS-CLOSURE.md:84-86`); (d) `unexecuted`: installed-device acceptance, Windows job-object/native-service shutdown, native helper, canary/Task 8, hosted, and every merge/push/deploy. If any gate failed, record the failure and the owning follow-up commit; do not weaken an assertion.

- [ ] **Step 3: Verify the note**

Run: `test -f docs/superpowers/reviews/2026-12-11-exit-durable-runs.md && grep -c 'unexecuted' docs/superpowers/reviews/2026-12-11-exit-durable-runs.md`
Expected: exit 0 and a positive count.

- [ ] **Step 4: Commit**

```bash
git add docs/superpowers/reviews/2026-12-11-exit-durable-runs.md
git commit -m "docs(runs): record exit-durable runs gate and limitations"
```

---

## Ordering and parallel lanes

- **Serial spine:** T1 → T2 → T3 → T4 → T5 → T6 → T7 → T8. Each task consumes the previous task's exact interfaces.
- **No safe code parallel lane:** T3–T6 all write `capabilities/runs.rs`; T4 and T5 also write `mcp.rs`/`http.rs`. Keep one writer per file at a time.
- **Documentation lane:** the review note's skeleton (evidence table headings and the `unexecuted` list) can be drafted after T4 in a separate file while T5–T7 run; only T8 may fill in gate results. No code dependency.
- **Merge discipline:** each task commits independently; the whole-branch gate runs once, serially, in T8.

## Risks

1. **In-flight overlap (highest).** Restart-safe Runs edits the same `Runs` seams (`accept`, `with_live`) and Honest Journal Rows edits `mcp.rs`; rebase after those branches land. Mitigation: additive `with_exit`/`with_live` delegation, no change to end-line facts or dedupe rows, and the exact Interfaces blocks above are the contract to preserve.
2. **Shutdown correctness is the whole point and is easy to fake.** A drain that only joins a prompt worker proves nothing about a deadline hit. Mitigation: both the prompt and deadline tests are mandatory, the deadline test asserts the pid is gone and the disposition is `interrupted` with no exit code, and the real SIGTERM witness exercises the actual binary.
3. **Durability vs. honesty conflict.** Writing an acceptance row before the answer can be read as "the command ran". Mitigation: the pending line carries only `id/at/digest`, the close line carries a closed disposition with no exit code, and the review note and verification tests assert that `interrupted` never reads back as success. A failed pending write refuses before any `accepted` answer.
4. **Resource pressure path.** Forcing a worker-spawn failure deterministically needs an injected seam; a test that merely lowers a real thread limit is flaky on CI. Mitigation: the `spawn_worker_with<F>` seam is injected in T6, mirroring the approved Kiln B2 pattern, and production delegates to it unchanged.
5. **Platform honesty.** Unix process-group kill and SIGTERM are not Windows service-stop semantics. Mitigation: all process tests are `#[cfg(unix)]`; Windows job-object behaviour is described as `unexecuted`, never claimed green.

## Self-review

- **Spec coverage:** direction `:77` and roadmap `:79-83` reliability work package → T2–T7; `RUNS-CLOSURE.md:69-73,84-86` mandatory wording and pre-hosted obligation → T1, T3, T5, T6, T7, T8; loop-goal priorities 1–2 → whole plan. No spec requirement lacks a task.
- **Step scan:** every test step names its assertions, every code step its exact symbol and file; no "handle edge cases" or undetermined body remains.
- **Type consistency:** `ExitDisposition::{Finished,Interrupted,WorkerUnavailable}`, `PendingFact`, `PendingLog::{open,close,open_ids,disposition_of}`, `Runs::with_exit`, `Runs::drain_workers`, `DrainSummary` and `RunsError::{PendingUnavailable,WorkerUnavailable}` keep one spelling in every task.
- **Review Focus:** all five inputs are pinned by named tests in T2, T3, T5, T6 and T7.
- **Proportion:** the plan decides files, names, boundaries and tests; it does not transcribe implementations.
