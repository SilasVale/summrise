# Recoverable Runs — Executor-Confirmed Identity, Idempotency and Honest Status Implementation Plan

**STATUS (2026-12-01): code-complete + APPROVED at `a7b383e1`; gate PASS; unpushed/unmerged; do not merge/deploy.** Docs-only closeout: see `.superpowers/sdd/RUNS-CLOSURE.md`.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the M2 reliability gap in `runs`: give an AI client a run it can accept without waiting, re-ask by an executor-confirmed id, and query a bounded live status — while an unconfirmed result stays `unknown` and a retry never starts a second process.

**Architecture:** One boot-scoped, in-memory `LiveRuns` store beside the existing durable `Runs` history. `runs.exec` gains two additive optional arguments (`idempotency_key`, `wait`) and records lifecycle states at the executor; a new read-only `runs.status` tool returns a bounded, cursor-paged view of a live run. The durable history row, output caps, process-group kill path, closed error vocabulary and tool authorization are unchanged. No new dependency, no persisted format, no console/panel/deploy change.

**Tech Stack:** Rust 2021 (`summrise-device`, `summrise-core` registry declarations, `axum` MCP boundary), existing serde/tokio only; Node gate `scripts/check-activity-contract.mjs` for the tool-verb parity check.

**Spec:**
- `docs/superpowers/plans/2026-11-23-user-first-product-roadmap.md:73-84` — Task 4 (M2): "稳定任务 ID、接收/运行/完成/失败/未知状态、受限输出游标及同一任务查询。幂等键须由执行端确认，不依赖前端按钮状态"; `:79` names the reliability work package that must be proved before new-user paths open.
- `docs/superpowers/specs/2026-11-23-user-first-product-direction.md:79-83,118` — "网络超时必须区分'确定未发送'和'结果未知'…丢响应后查询同一任务；幂等键与执行状态要由设备确认"; M2 completion standard `:112` "丢响应不重复执行；失败输出可见".
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:19,45-52,58-66` — priority #2 is "结果未知、断线恢复、审计连续性、数据完整性"; hard constraint "不把未知结果显示为成功、空结果或已停止" and "不自动重试结果未知的副作用".
- `docs/PRODUCT.md:31-44,61-65` — a *Session* whose failure is "it said it ran it with no evidence", and pillar 3 "record and brake"; the run id and its honest status are that evidence.
- Current code gap at base `6176ce20`: `device/device/src/capabilities/runs.rs:397` `Runs::exec` blocks to completion and `:2313-2352` `call` maps one synchronous result; `ExecResult` (`:171`) and `Record` (`:193`) have a final outcome but no state, no output cursor and no idempotency key, and `runs.get` (`:546`) reads only the final history row. No `runs.begin`/`runs.status`/idempotency symbol exists anywhere in the tree (verified by grep).

## Workstream choice and evidence

**Picked: recoverable runs (M2 Task 4)** — the highest-value item that is *not* already approved or in flight, is a named product deliverable rather than a speculative feature, and is fully verifiable on this Linux host with Rust bin tests, the Node contract gate and `scripts/check.sh`.

- Already closed, so not candidates: Kiln V1 (`f9864c14`), Panel Stage 3 (`6176ce20`), Helper H1 (`2e862365`), Kiln V1.1 (`ca2e75a6`), console local trust (`1eeb704d`) — all `*.md` closeouts in `.superpowers/sdd/`; Panel Stage 4 (bounded file diff) is in flight on `feat/panel-stage4` with its own plan and reviewer stream. The "no implicit panel work session" item is a privacy ruling (`PANEL-STAGE3-CLOSURE.md:62`), not debt; canary/Task 8 device acceptance and all merge/push/deploy are **operator-gated** and appear nowhere in this plan; hosted multi-tenant isolation is explicitly out of scope (`PRODUCT.md:25-27`, `CONSOLE-TRUST-CLOSURE.md:5-9`).
- Real defect, not taste: a client whose MCP response is lost after `runs.exec` returns cannot tell whether the command ran, and calling `runs.exec` again spawns a **second process with side effects**. This is exactly the "unknown result silently retried" failure the product direction forbids, on the capability that is the hub's "hands" (`PRODUCT.md:55-57`).
- Genuinely open: no idempotency key, no accept/query split and no live state exists in `runs.rs`, `device/core/src/capabilities/runs.rs` (three tools only, `:20-39`), or `activity_contract.rs:708,866` (13 verbs, no run-status verb). The reliability topics that *are* closed (bus lag/reset, UTF-8 history tails, capture incompleteness) are deliberately not reopened — rule 10 of `PRODUCT.md:128-129`; this plan adds only the missing run-identity half.
- Cheap and safe here: `runs.rs` already owns spawn, process-group kill, concurrent pipe drain, bounded capture and history rotation (`runs.rs:397-562,632-779`); the store and new tool are additive, and no existing audit or authorization path is rewritten.

## Dependency and execution precondition

Written against `feat/panel-stage3` **code/gate HEAD `6176ce20`** (branch tip `dff703b2` is docs-only), the same base Panel Stage 4 uses. Create a **fresh worktree** `.superpowers/worktrees/recoverable-runs`, branch `feat/recoverable-runs`, with `superpowers:using-git-worktrees` before Task 1. Do not touch `.superpowers/worktrees/panel-stage4`, `panel-stage3`, `console-trust`, any `helper-*`/`kiln-*`, or the dirty main worktree. If the operator later merges the approved branches into `main`, rebase this branch onto that integrated commit before review; do not merge or push here.

Shared host discipline: before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; `export PATH=/home/zss/.cargo/bin:$PATH`; `--offline -j 2`; never `--release`; run cargo with `--manifest-path device/Cargo.toml` from the worktree root; run Node with `--test-concurrency=1`. No command output, file content, token or id becomes an evidence file. Every Windows/device-native/canary case is recorded `unexecuted`, never green. Write scopes are single-owner per commit: `runs_live.rs` T1 then T2; `capabilities/runs.rs` T2→T3→T4→T5 (one writer, in that order); `device/core/src/capabilities/runs.rs` T6; `activity_contract.rs` + `check-activity-contract.mjs` + `mcp.rs` T7; review note T8.

## Global Constraints

- The durable shape is unchanged: `runs.jsonl` / `runs.1.jsonl` rows, `PREVIEW_CHARS`, 1 MiB stdout/stderr heads, `HISTORY_LINES = 10_000`, `history_recorded`, and the `ToolError` vocabulary are byte-identical. No new persisted file, no at-rest output bodies.
- Live state is **boot-scoped process memory only**: `LIVE_MAX_RUNS = 64`, `LIVE_MAX_OUTPUT_BYTES = 64 * 1024`, `LIVE_MAX_KEY_BYTES = 128`, `LIVE_MAX_STATUS_PAGE = 64 * 1024`; oldest accepted run evicted first. A device restart means **no live record**, never an invented terminal state.
- Idempotency is executor-confirmed: a key is replayed only when the canonical accepted request matches exactly; a reused key with a different request is a typed `idempotency_conflict`. No client-side button state is a key, and no retry of an `unknown` result spawns a process.
- `unknown` is never success, empty or stopped: a live run whose terminal state cannot be confirmed answers `state: "unknown"` with `isError: true` and no fabricated exit code; a cursor older than the retained window is `pruned`, not an empty page.
- `runs.status` is a read-only tool: it never starts, stops or mutates a run; it carries only an id, an optional bounded cursor and the same loopback/panel-token/authorization gates every other device tool uses. No id, output byte, host path or secret appears in an error sentence.
- No new dependency, no `Cargo.toml`/`Cargo.lock` change, no schema version bump, no console/panel/Activity fixture reclassification, no push/merge/deploy/canary/Task 8 step.

## Review Focus

These five inputs are what the spec implies but the current synchronous happy path never exercises. Each names the task whose tests pin it.

- Two clients send the same key: one process, one id; a changed request with that key is refused, not executed → Task 3 `a_replayed_key_returns_the_same_id_without_a_second_spawn`, `a_key_reused_with_a_different_request_is_an_idempotency_conflict`.
- A response is lost after accept: querying the same id returns the executor's real state; an unconfirmed run is `unknown`, never `succeeded`/empty → Task 2 `an_unconfirmed_live_run_is_unknown_not_success`, Task 5 `a_status_for_an_unknown_run_is_an_error_with_no_fabricated_exit_code`.
- A long run's output grows past a page: a bounded cursor page with `truncated: true`, and a too-old cursor says `pruned` → Task 1 `output_is_bounded_and_an_old_cursor_is_pruned`, Task 5 `a_status_page_is_bounded_and_says_when_it_cut`.
- A spawn-time refusal or a device restart: no live run is created and a later status is `no_such_run`, not a false "failed/completed" → Task 2 `a_pre_spawn_refusal_creates_no_live_run`, Task 5 `a_fresh_store_has_no_live_run`.
- The 13-verb catalogue and audit end-line drift: adding `runs.status` must update the Rust/Node verb parity and never turn a `failed`/`unknown` end line into success → Task 7 `the_status_verb_is_present_in_both_catalogues`, `an_unknown_end_line_is_not_success`.

---

### Task 1: Boot-scoped live-run store

**Files:**
- Create: `device/device/src/runs_live.rs`
- Modify: `device/device/src/main.rs:21` (one `mod runs_live;` beside the other `mod` items)
- Test: inline `#[cfg(test)] mod tests` in the new file

**Interfaces:**
- Consumes: nothing.
- Produces: `pub(crate) enum RunState { Accepted, Running, Succeeded(i32), Failed(i32), TimedOut, Signalled, Cancelled, Unknown }` (clone/copy, `as_str` → `accepted|running|succeeded|failed|timed_out|signalled|cancelled|unknown`); `pub(crate) struct LiveRun { pub id: String, pub key: Option<String>, pub request: String, pub state: RunState, pub output: Vec<u8>, pub output_truncated: bool, pub started_at_ms: u64, pub finished_at_ms: Option<u64> }`; `pub(crate) enum AcceptOutcome { New(String), Replay(String), Conflict, InvalidKey }`; `pub(crate) struct StatusPage { pub state: RunState, pub output: Vec<u8>, pub cursor: u64, pub next_cursor: Option<u64>, pub truncated: bool, pub pruned: bool }`; `pub(crate) struct LiveRuns` with `new() -> Self`, `accept(&self, id: &str, key: Option<&str>, request: &str) -> AcceptOutcome`, `set_state(&self, id: &str, state: RunState)`, `append_output(&self, id: &str, bytes: &[u8])`, `page(&self, id: &str, cursor: u64) -> Option<StatusPage>`. Constants `LIVE_MAX_RUNS`, `LIVE_MAX_OUTPUT_BYTES`, `LIVE_MAX_KEY_BYTES`, `LIVE_MAX_STATUS_PAGE` with the values in Global Constraints. `accept` compares the full canonical `request` string (no hash), returns `InvalidKey` for a key over `LIVE_MAX_KEY_BYTES` (never truncates or stores it), and evicts FIFO. No file I/O, no global/`OnceLock`, no logging, no path in `Debug` text.

- [ ] **Step 1: Write the failing tests.** Add `a_replayed_key_returns_the_same_id`, `a_key_reused_with_a_different_request_is_a_conflict`, `output_is_bounded_and_an_old_cursor_is_pruned`, `an_unconfirmed_live_run_is_unknown_not_success`, `a_fresh_store_has_no_live_run` (a second `LiveRuns::new()` answers `None`), and `the_oldest_live_run_is_evicted_at_the_cap`.
- [ ] **Step 2: Run to verify RED.** `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_live` → compile FAIL (module/types absent).
- [ ] **Step 3: Implement.** A `Mutex<VecDeque<LiveRun>>` with a linear key lookup (bounded at 64), output appended as the capped head with `output_truncated` set when cut, and `page` returning a `Vec<u8>` slice `[cursor .. cursor + LIVE_MAX_STATUS_PAGE]` with `pruned: true` when `cursor` is past the retained head start. No new dependency.
- [ ] **Step 4: Run GREEN.** Same command → 6 passed. Then the whole bin target `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` → all pass.
- [ ] **Step 5: Commit.** `git add device/device/src/runs_live.rs device/device/src/main.rs && git commit -m "feat(runs): add a boot-scoped live run store with executor-confirmed states"`.

### Task 2: Record the run lifecycle in `Runs`

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:367` (`Runs`), `:381,386` (`new`/`with_limits`), `:397` (`exec`), `:546` (`get`)
- Test: inline tests beside `a_run_is_recorded_with_its_result_and_read_back_by_id` (`:1980`)

**Interfaces:**
- Consumes: `LiveRuns`, `AcceptOutcome`, `RunState`, `StatusPage` (Task 1).
- Produces: `Runs` gains `live: Arc<LiveRuns>` and `pub(crate) fn with_live(data: &Path, files_root: &Path, limits: Limits, live: Arc<LiveRuns>) -> Runs`; `new` builds one store. `exec` calls `live.accept(&id, None, &canonical_request)` **after validation and immediately before spawn**, then `set_state(Running)`, appends each bounded stream head as it is captured, and maps the existing terminal facts to `Succeeded(code)` / `Failed(code)` / `TimedOut` / `Signalled` / `Unknown` on every return path. A pre-spawn refusal records nothing. `pub(crate) fn status(&self, id: &str, cursor: u64) -> Option<StatusPage>` delegates to `live.page`. `get` and the durable row stay byte-identical.

- [ ] **Step 1: Write the failing tests.** Add `a_completed_run_reaches_a_terminal_live_state`, `a_timeout_reaches_timed_out_not_success`, `a_pre_spawn_refusal_creates_no_live_run`, and `an_unconfirmed_live_run_is_unknown_not_success` (call `set_state(Unknown)` through a test seam and assert `page` reports `Unknown`).
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_live_lifecycle` → compile FAIL (no `Runs.live` / `status`).
- [ ] **Step 3: Implement.** Thread the shared store through both constructors; place the state writes so no early return skips the terminal transition (a single `finish` closure called from each match arm). Keep spawn, kill, capture and history code unchanged.
- [ ] **Step 4: Run GREEN.** Focused → 4 passed; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` → all run tests pass.
- [ ] **Step 5: Commit.** `git add device/device/src/capabilities/runs.rs && git commit -m "feat(runs): record accepted, running and honest terminal states"`.

### Task 3: Executor-confirmed idempotency on `runs.exec`

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:148` (`ExecRequest`), `:2391` (`RunsExecArgs`), `:2313-2352` (`call`), `:397` (`exec`); `device/core/src/capabilities/runs.rs:42-77` (`exec_schema`), `:14` (`GUIDE`)
- Test: inline tests in `runs.rs` near `call`'s argument tests; schema assertions in `mcp.rs:3122-3132`

**Interfaces:**
- Consumes: `AcceptOutcome`, `Runs::live` (Tasks 1–2).
- Produces: `ExecRequest` and `RunsExecArgs` gain `idempotency_key: Option<String>`; `exec_schema` gains a bounded `idempotency_key` string property (`maxLength: LIVE_MAX_KEY_BYTES`) with `required` still `["command"]` and `additionalProperties: false`. `Runs::exec` passes the key to `live.accept`: `New` → spawn as today; `Replay(id)` → return the stored id/state without spawning; `Conflict` → `RunsError::IdempotencyConflict` mapped to `ToolError::Refused` with kind `idempotency_conflict`; `InvalidKey` → `RunsError::InvalidIdempotencyKey` mapped to `ToolError::Refused` with kind `invalid_idempotency_key`. The canonical request string is the deterministic JSON of the accepted fields with `idempotency_key` removed.

- [ ] **Step 1: Write the failing tests.** Add `a_replayed_key_returns_the_same_id_without_a_second_spawn` (use a command that appends to a temp counter file; two accepted calls → one line), `a_key_reused_with_a_different_request_is_an_idempotency_conflict`, and `a_key_over_the_length_cap_is_refused_before_spawn`.
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 idempotency` → compile FAIL (field/kind absent).
- [ ] **Step 3: Implement.** Add the field with `#[serde(default)]`, the schema property, the GUIDE sentence, and the `accept` branch before `Command::spawn`. No dedupe in JS, no sleep, no global map outside `LiveRuns`.
- [ ] **Step 4: Run GREEN.** Focused → 3 passed; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` and `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 schema` (existing schema assertions still pass with `required` unchanged).
- [ ] **Step 5: Commit.** `git add device/device/src/capabilities/runs.rs device/core/src/capabilities/runs.rs && git commit -m "feat(runs): confirm run idempotency at the executor"`.

### Task 4: Non-blocking accept on `runs.exec`

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:148,2391` (`wait`), `:397` (`exec`), `:2313-2352` (`call`)
- Test: inline tests in `runs.rs`

**Interfaces:**
- Consumes: the live lifecycle (Task 2) and `spawn_blocking` worker already used at `:2332`.
- Produces: `wait: Option<bool>` (default `true`) on both request types and in the schema. `wait: false` spawns the blocking worker and returns **immediately** with a wire answer `{id, state: "accepted", accepted: true}`; the worker still owns the child, drains both pipes under the existing caps, reaps on timeout and writes the same durable row. `wait: true` and the absent field keep today's exact answer and error behavior byte-for-byte.

- [ ] **Step 1: Write the failing tests.** Add `an_accepted_run_returns_before_the_command_finishes` (`sleep` command, assert elapsed bound and `state == "accepted"`), `an_accepted_run_still_reaches_a_terminal_live_state_and_history_row` (poll `status`, then `get`), and `wait_false_does_not_mask_a_spawn_refusal` (nonexistent program → immediate refusal, no live run).
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 accepted_run` → compile FAIL (`wait` absent).
- [ ] **Step 3: Implement.** Split `exec` into `accept` (validate + reserve id + spawn the worker) and the existing blocking body; keep one `finish` seam so both paths publish terminal state. Do not detach a child from its reaper.
- [ ] **Step 4: Run GREEN.** Focused → 3 passed; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` → all pass, including timeout and process-group tests.
- [ ] **Step 5: Commit.** `git add device/device/src/capabilities/runs.rs device/core/src/capabilities/runs.rs && git commit -m "feat(runs): accept a run without waiting for its child"`.

### Task 5: Read-only `runs.status` tool

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:2299` (`owns`), `:2308` (`names`), `:2313` (`call`), `:546` (`status` wiring); add `RunsStatusArgs { id: String, cursor: Option<u64> }` beside `RunsIdArgs` (`:2415`)
- Test: inline tests in `runs.rs` and the MCP call tests near `mcp.rs:4364`

**Interfaces:**
- Consumes: `Runs::status(id, cursor)` from Task 2, `StatusPage` from Task 1.
- Produces: `"runs.status"` → JSON `{id, state, exit_code: number|null, output: string, cursor: number, next_cursor: number|null, truncated: bool, pruned: bool, history_recorded: bool}`. Success states (`accepted|running|succeeded|timed_out|signalled|cancelled`) return `isError: false`; `failed`, `unknown` and an absent id return `ToolError` with no output bytes. `cursor` defaults to 0 and is capped by `LIVE_MAX_STATUS_PAGE`; output is valid UTF-8 with replacement only at a byte boundary, never a lossy claim of clean text. No mutation, no second root.

- [ ] **Step 1: Write the failing tests.** Add `a_status_page_is_bounded_and_says_when_it_cut`, `a_status_for_an_unknown_run_is_an_error_with_no_fabricated_exit_code`, `a_fresh_store_has_no_live_run`, `a_status_for_another_device_is_not_inferred`, and `a_status_never_starts_a_run` (assert no history row added by a status call).
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_status` → compile FAIL (tool absent).
- [ ] **Step 3: Implement.** Add the `owns`/`names` arm, the parse-with-`deny_unknown_fields` args, and a read-only `call` arm that maps `StatusPage` to the wire shape without touching `Runs::exec` or the history file.
- [ ] **Step 4: Run GREEN.** Focused → 5 passed; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` → all pass.
- [ ] **Step 5: Commit.** `git add device/device/src/capabilities/runs.rs && git commit -m "feat(runs): add a bounded read-only run status tool"`.

### Task 6: Declare the tool and keep the catalogue honest

**Files:**
- Modify: `device/core/src/capabilities/runs.rs:14` (`GUIDE`), `:17-40` (`CAPABILITY.tools`), add `status_schema()` beside `:95`; `device/device/src/mcp.rs:3312` (exact `tools/list` expectation), `:3122-3132` (schema assertions)
- Test: the two mcp.rs assertion blocks above

**Interfaces:**
- Consumes: `runs.status` from Task 5.
- Produces: a fourth `ToolDef { name: "runs.status", destructive: false, schema: Some(status_schema) }` after `runs.get`; `status_schema` has `id` required, optional integer `cursor` (`minimum: 0`), `additionalProperties: false`. `GUIDE` names `runs.status` as read-only and states that an unconfirmed run is reported unknown. `tools/list` expectations include the new name in the registry's order; `runs.exec` schema assertions add `idempotency_key`/`wait` properties while `required` stays `["command"]`.

- [ ] **Step 1: Write the failing tests.** Extend the `tools/list` exact vector with `runs.status`; assert `schema("runs.status")["required"] == json!(["id"])`, `schema("runs.exec")["properties"]["idempotency_key"]["maxLength"]`, and that `schema("runs.exec")["required"]` is still `["command"]`.
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 tools_list` → FAIL on the missing tool/schema.
- [ ] **Step 3: Implement.** Add the declaration, schema and GUIDE sentence; change no other capability's declaration.
- [ ] **Step 4: Run GREEN.** Focused → PASS; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 mcp` → all pass.
- [ ] **Step 5: Commit.** `git add device/core/src/capabilities/runs.rs device/device/src/mcp.rs && git commit -m "feat(runs): declare runs.status in the capability catalogue"`.

### Task 7: Audit and summary parity for the new states

**Files:**
- Modify: `device/device/src/activity_contract.rs:708` (`event_summary`), `:866` (`tool_verb`), `:1252,1275,1300-1318` (expectation/catalogue tests); `scripts/check-activity-contract.mjs:44-82` (Node `toolVerbs`) and its parity enforcement near `:735-771`; `device/device/src/mcp.rs:2308,2387,2414` (run-id extraction / end-line honesty)
- Test: the Rust catalogue tests plus `node scripts/check-activity-contract.mjs`

**Interfaces:**
- Consumes: `runs.status` declaration (Task 6) and the existing `runs.exec` audit halves.
- Produces: `event_summary("runs.status", …)` is the exact string "Checked a run's status"; `tool_verb("runs.status")` is "check a run's status". Verbs in Rust and Node are the same ordered key set. The `runs.exec` begin half still carries `run_id`; the end half maps `unknown` to `error_kind: "unknown_result"` and never `success`. A `runs.status` call gets its own audit begin/end but no second `run_id` claim.

- [ ] **Step 1: Write the failing tests.** Add `the_status_verb_is_present_in_both_catalogues` (Rust expectation map and the Node checker) and `an_unknown_end_line_is_not_success` (drive a live run into `Unknown` and assert the audit end has `error_kind == "unknown_result"` and no success wording).
- [ ] **Step 2: Run to verify RED.** `node scripts/check-activity-contract.mjs` → FAIL on the missing verb; `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 operation_summary_tool_verb` → FAIL on the missing Rust entry.
- [ ] **Step 3: Implement.** Add the two strings, extend `mcp.rs`'s run-id/end-line guards for the new states, and add the Node verb in the same commit so the parity gate cannot drift. No fixture is weakened or reclassified.
- [ ] **Step 4: Run GREEN.** Both commands → PASS; then `node --test --test-concurrency=1 scripts/*.test.mjs` → all pass.
- [ ] **Step 5: Commit.** `git add device/device/src/activity_contract.rs scripts/check-activity-contract.mjs device/device/src/mcp.rs && git commit -m "test(runs): keep run status summaries and audit end lines honest"`.

### Task 8: Whole-branch gate and review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-04-recoverable-runs.md` (committed). No production code here; a gate-found defect returns to its owning task.

**Interfaces:**
- Consumes: Tasks 1–7 and their evidence paths.
- Produces: one audit line per Review Focus item (test name + command + evidence path), a seven-task status table with commits and verdicts, a bounded-evidence table (caps, state vocabulary, idempotency codes, cursor semantics), one explicit `unexecuted` line for installed-device/Windows-native/canary/hosted cases, and a "deliberately not reopened" list (durable history shape, bus/UTF-8 reliability work, no UI, no hosted isolation, no deploy) per PRODUCT.md rule 10.

- [ ] **Step 1: Run the full gate serially.** From the worktree root, with the cargo/rustc guard before each block: `PATH=/home/zss/.cargo/bin:$PATH scripts/check.sh` → every CI-derived step exit 0, 0 `FAILED`. Record the log under the gitignored SDD evidence dir.
- [ ] **Step 2: Re-run the cheap chains.** `node scripts/check-activity-contract.mjs && node --test --test-concurrency=1 scripts/*.test.mjs && (cd device/console/web && npm run typecheck && npm test)` → exit 0; assert the fixture count and every assertion count are unchanged or strictly higher.
- [ ] **Step 3: Write the review note.** Include the exact statement that no run output, key body or token entered an evidence file, and that no push/merge/deploy/canary/device step was performed.
- [ ] **Step 4: Commit.** `git add docs/superpowers/reviews/2026-12-04-recoverable-runs.md && git commit -m "docs(runs): record recoverable-runs gate evidence"`.

---

## Task Ordering and Dependencies

| Task | Depends on | Parallel-safe lane | Reason |
| --- | --- | --- | --- |
| 1 | fresh worktree at `6176ce20` | A (`runs_live.rs`) | Pure logic; fixes every cap, state name and key shape later tasks quote. |
| 2 | 1 | A (`capabilities/runs.rs`, first owner) | Needs the store; the only lifecycle writer. |
| 3 | 2 | A (same file, second owner) | Follows Task 2's commit before adding idempotency. |
| 4 | 3 | A (same file, third owner) | Needs the `accept` seam; no second writer in `runs.rs`. |
| 5 | 2, 4 | A (same file, fourth owner) | Needs terminal states and accepted runs; read-only tool. |
| 6 | 5 | B (`core/capabilities/runs.rs` + `mcp.rs`) | Declaration can be written once the tool's wire shape is fixed. |
| 7 | 6 | C (`activity_contract.rs` + `check-activity-contract.mjs` + `mcp.rs`) | Summary/audit parity; `mcp.rs` second owner, after Task 6 commits. |
| 8 | 1–7 | merge gate | Sole owner of the review note; serializes all heavy commands. |

**Dispatch now: Task 1 alone, one writer.** It has no dependency, it fixes the state vocabulary and caps every later task quotes, and it is verifiable with one small Rust bin test filter. After it is reviewed, Task 2 starts in lane A and no other task may write `capabilities/runs.rs`; Tasks 6/7 wait for the tool shape. No `Cargo.toml` change is expected, so no `device/Cargo.lock` resolution. Each task has its own RED→GREEN evidence and commit, so a reviewer can reject one without disturbing its neighbours.

## Known Risks

1. **Duplicate side effects / false replay.** A retry after a lost response must never spawn a second process, and a replay must not be granted to a different request that reuses the key. Mitigation: `LiveRuns::accept` compares the full canonical request, `Conflict` refuses before spawn (Task 3), and the two-process counter test pins exactly one spawn; an `unknown` result is never retried automatically (Global Constraints).
2. **Child lifetime regression.** Splitting accept from wait can leak a zombie, leave a pipe open or drop a timeout. Mitigation: the accepted path reuses the existing `join_capture`, process-group kill and history-append seams (Task 4), the timeout test is rerun unchanged, and `an_accepted_run_still_reaches_a_terminal_live_state_and_history_row` requires both the live terminal state and the durable row.
3. **Honesty and catalogue drift.** A new state/tool can quietly make `unknown` look successful or break the 13-verb Rust/Node parity that Stage 3 pinned. Mitigation: `unknown` is a typed error with no fabricated exit code (Tasks 5/7), the end-line guard is pinned by `an_unknown_end_line_is_not_success`, verb and schema updates land in the same commit (Tasks 6/7), and Task 8 reruns the full contract/Node/web gate without relaxing a fixture.
4. **Unmerged base and file overlap.** The base is an APPROVED but unpushed/unmerged branch; `main` is dirty with unrelated work and Panel Stage 4 owns `http.rs`/panel files. Mitigation: fresh worktree at `6176ce20`, no `http.rs`/panel/JS ownership in this plan, one writer per file, rebase onto the integrated main only if the operator merges first, and no merge/push/deploy anywhere here.
5. **Evidence honesty.** Rust unit tests prove this on the Linux build host only; no installed Windows device, native helper, canary or hosted path is exercised. Mitigation: Task 8 records those classes `unexecuted` and makes no deploy-readiness claim, matching the four completed closeouts.
