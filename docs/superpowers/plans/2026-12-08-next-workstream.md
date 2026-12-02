# Console Run Recovery — Honest Status and Outcomes in the Operator's Client Implementation Plan

> **STATUS (2026-12-01):** code-complete + APPROVED at cd188f1b; gate PASS; unpushed/unmerged; do not merge/push/deploy/contact device/run canary. Gate report: .superpowers/sdd/console-runs-t9-report.md.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the *client-facing* half of the M2 reliability promise: give the operator's own console the same honest run facts the device already emits — an idempotency key on submit, a `runs.status` recovery path after a lost response, and an Activity row that never paints an unconfirmed run as `ok` or `failed` — so "the command may have run" becomes a checkable run id instead of a blind retry.

**Architecture:** Everything the device needs already exists at the base commit (`runs.exec` `idempotency_key`/`wait`, read-only `runs.status`, closed `unknown_result`/`run_failed` end-line vocabulary). This plan changes only the console edge, in two languages: (1) the React page gains one pure run-state contract (`runFormat.ts`), one bounded status reader (`runStatus.ts`), and honest rendering in `RunForm.tsx` / `RunsPage.tsx`; (2) the Rust console adds one pure `run_verdict(reply)` beside the existing `run_body`/`run_detail` and carries the verdict's `error_kind`/`outcome` onto the live `/events` frame, which the web reader projects as a distinct neutral `unknown` state. No device tool, schema, durable row, registry count, audit vocabulary, dependency or persisted format changes.

**Tech Stack:** React 19 / TypeScript 5 / Vitest / jsdom in `device/console/web`; Rust 2021 `summrise-console` (`serde_json`, existing seams only); Node 22 gate scripts and real `/usr/bin/google-chrome` headless browser gate. No new dependency, no `Cargo.toml`/`Cargo.lock` change.

**Spec:**
- `.superpowers/sdd/RUNS-CLOSURE.md:66-86` — carry-forward items 2 and 5 and the **explicit pre-hosted-rollout obligation** (`:84-86`): clients "must treat `accepted` as non-durable until they observe a terminal `runs.status` state or a `runs.get` row", and this "must be carried into any hosted rollout and **client-facing text** before new-user paths open." This plan is that client-facing text and the mechanism behind it; hosted rollout itself stays out of scope.
- `docs/superpowers/plans/2026-12-04-next-workstream.md` / `RUNS-CLOSURE.md:26-30` — the APPROVED device work shipped `idempotency_key`, `wait:false` accept, `runs.status` (nine-field wire `{id,state,exit_code,output,cursor,next_cursor,truncated,pruned,history_recorded}`), and `unknown` replay answers `{id, state:"unknown", replayed:true}` with no exit code.
- `docs/superpowers/plans/2026-12-07-next-workstream.md:533-535` (Risk a, explicitly *not* changed there) — "the `unknown`→`failed` label in the console Activity adapter is a separate product question and is deliberately not changed here." Today `sessionActivity.ts:211,242,255` maps every `ok === false` to `failed` and every `ok === true` to `ok`, so a device-verdict `unknown_result` is mislabelled on the operator's own Activity page even though the device audit end line says `unknown_result`.
- `docs/superpowers/specs/2026-11-23-user-first-product-direction.md:79-83,112,126` — "网络超时必须区分'确定未发送'和'结果未知'…丢响应后查询同一任务"; M2 standard "丢响应不重复执行；失败输出可见"; "不把未知显示为成功、零条或已停止".
- `docs/superpowers/plans/2026-11-23-user-first-product-roadmap.md:79-83` — Task 4: "同键重试和断网重连不会重复启动"; "禁止把'没有读到'补成空结果"; "Activity 定位到准确机器、任务和已有会话".
- `docs/PRODUCT.md:42-43,61-65,137-145` — *Session*'s failure is "it said it ran it" with no evidence; pillar 3 "record and brake"; "audit completeness: calls that left a row, and calls that did not".
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:19,45-52,58-66` — priority 2 "结果未知、断线恢复、审计连续性、数据完整性"; hard constraint "不把未知结果显示为成功、空结果或已停止"; "不自动重试结果未知的副作用"; no push/merge/deploy.

## Workstream choice and evidence

**Picked: the console-side recovery and honest-outcome slice of M2.** It is the one named obligation from the Recoverable Runs closeout that is still open, is a real user-visible defect, and is fully verifiable on this Linux host with Vitest, `tsc`, Rust unit tests and the existing real-Chrome browser gate.

- **Real defect, not taste.** The device has answered `unknown` honestly since `a7b383e1`, but the operator's own run form still submits `runs.exec` with no `idempotency_key` and has no path to `runs.status` (`device/console/web/src/RunForm.tsx:86-104`); a lost response produces only the prose "Check the history before running it again" (`:331-341`) — which invites the exact blind retry the M2 standard forbids. Meanwhile the Activity reader collapses `unknown` into `failed` (`sessionActivity.ts:211`) or `ok` (`liveActivity.ts:322` builds `ok` from the HTTP status, and an `unknown` replay is `Ok(text)`), so the operator's two surfaces disagree with the device's own audit.
- **Named and genuinely open.** `RUNS-CLOSURE.md:84-86` makes the client-facing copy a pre-hosted-rollout obligation; the Honest Journal Rows plan explicitly defers the `unknown`→`failed` label as "a separate product question" (`:535`). No `RunStatus`, `runStateSentence`, `runVerdict` or `error_kind` field exists in `device/console/web/src` or `device/console/src/http.rs`'s `LiveCall` at the base commit (verified by grep and reads, not re-derived).
- **Why it beats the alternatives.** Kiln V1/V1.1, Panel Stage 3/4, Helper H1, console local trust and Recoverable Runs are APPROVED with residuals either ruled or routed to operator-only canary/Task 8, hosted deploy or Windows acceptance (`KILN-V11-CLOSURE.md:67-85`, `PANEL-STAGE3-CLOSURE.md:57-68`, `PANEL-STAGE4-CLOSURE.md:54-74`, `HELPER-H1-CLOSURE.md:34-58`, `CONSOLE-TRUST-CLOSURE.md:68-89`). Verifiable Receipts (T8 remaining), Restart-safe Runs (T1 in flight) and Honest Journal Rows (T1 in flight) must not be displaced. The other open carry-forwards are smaller or not agent-work: verb-order parity is a two-line hardening, the legacy `Runs::exec` wrapper is cleanup, the orphan-child/thread-fallback decision is a deferred supervisor design, and the Receipts T8 obligations are doc statements plus a bounded CLI read. Hosted multi-tenant isolation is out of scope (`PRODUCT.md:25-27`, `CONSOLE-TRUST-CLOSURE.md:5-9`); merge/push/deploy/canary are OPERATOR-GATED (`2026-12-02-integration-readiness.md:7-9,168`).
- **Disjoint from every in-flight branch.** Receipts touches `core/receipt.rs`, `device/device/Cargo.toml`, `src/bin/summrise-receipt.rs`, `scripts/verify-receipt*`, `device/device/tests/receipt_*`; Restart-safe touches `runs_live.rs`, `runs_dedupe.rs`, `capabilities/runs.rs`, `tests/runs_restart.rs`; Honest Journal touches `mcp.rs` and `capabilities/journal.rs`. This plan touches only `device/console/web/src/{runFormat,runStatus,RunForm,runHonesty,liveActivity,sessionActivity,sessionSpine,RunsPage}*`, `device/console/web/scripts/browser-gate.mjs`, `device/console/src/http.rs` and one review note. No `Cargo.toml`/`Cargo.lock` edit, so no lockfile overlap.
- **No product ruling needed.** The tool exists, the wire is fixed, and the change is additive on the console edge; no hosted account, no device upgrade, no new permission, no new tool.

## Dependency and execution precondition

Written against **`feat/recoverable-runs` TRUE FINAL HEAD `a7b383e1678229bd0dec76896994e66974d796d8`** (code/gate head `ae8934e3`; production code identical). That branch is code-complete/APPROVED and already carries `runs.status` and the end-line `unknown_result` vocabulary. Create a fresh worktree `.superpowers/worktrees/console-run-recovery`, branch `feat/console-run-recovery`, with `superpowers:using-git-worktrees` before Task 1. Do **not** touch `.superpowers/worktrees/verifiable-receipts`, `restart-safe-runs`, `honest-journal-rows`, `recoverable-runs`, `panel-stage4`, `panel-stage3`, `console-trust`, any `helper-*`/`kiln-*` worktree, or the dirty main worktree. If the operator later integrates the approved branches into `main`, rebase; the expected text overlap is `device/console/src/http.rs` (console-trust rewired handlers there) and `device/console/web/src/App.tsx` (not edited here) — no semantic conflict is expected. **Do not merge, push, deploy, touch a device, or perform canary/Task 8 steps in this workstream.**

Shared host discipline: before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; `export PATH=/home/zss/.cargo/bin:$PATH`; `--offline -j 2`; never `--release`; cargo with `--manifest-path device/Cargo.toml` from the worktree root. Node/Vitest with `--test-concurrency=1` where applicable; if `device/console/web/node_modules` is missing, symlink the main worktree's existing gitignored install — no source or lockfile change. No command output, token, key, command body, output preview, host path or secret enters an evidence file. Every Windows-native/device-native/installed-device/hosted case is recorded `unexecuted`, never green. Write scopes are single-owner per commit: `runFormat.ts` T1; `runStatus.ts` T2; `RunForm.tsx` T3 → T4 (one writer, in order); `runHonesty.ts` T5; `device/console/src/http.rs` T6; `liveActivity.ts`/`sessionActivity.ts`/`sessionSpine.ts` T7 (one writer); `RunsPage.tsx` T8; `browser-gate.mjs` + review note T9.

## Global Constraints

- The device wire is fixed: `runs.status` answer is `{id,state,exit_code,output,cursor,next_cursor,truncated,pruned,history_recorded}`; accept is `{id,state:"accepted",accepted:true}`; restart replay is `{id,state:"unknown",replayed:true}`. The console must not add a field to either, must not treat `output` as a full log, and must not invent an exit code, duration or success word for `accepted`/`unknown`.
- One status path: `readRunStatus` is the only reader of `runs.status`; a transport failure, a `no_such_run` refusal and a pre-restart id are three distinct honest states, never an empty success page.
- Run-state vocabulary is closed and ordered by honesty: `accepted` (non-durable), `running`, `unknown` (result not confirmed), `succeeded` (observed exit 0), `failed` (observed non-zero), `no_such_run` (device has no row). `unknown` is never rendered as `succeeded`, `failed`, empty or stopped; `accepted` is never rendered as completed.
- The web page mints one `idempotency_key` per submit attempt with `crypto.randomUUID()`; a re-submit of the *same* attempt (double click, retry after a refused send) reuses it; a fresh user submit mints a new one. The console never guesses whether the device started the command from the key alone.
- A "Check status" action is manual and bounded: no background polling, at most one in-flight status read per run, and a typed refusal names the next action ("the run id is from another device / has aged out; check the history").
- The Rust console's live event gains two **additive** fields (`error_kind`, `outcome`) derived from the existing `run_body(reply)`; no other tool's frame carries them, both are capped and are closed names/phrases — never a command, argument, path, secret, output body or raw bytes.
- `runs.status` stays ExemptRead on the device; this plan neither changes the registry nor grants a client a permission it did not have. The console's own operator session and its grant path keep their existing authorization exactly.
- No new dependency, no `Cargo.toml`/`Cargo.lock` change, no new MCP tool, no schema/catalogue/14-verb change, no change to `events.jsonl`/`runs.jsonl`, no persisted artifact other than the review note. Operator-gated and unexecuted: installed-device acceptance, Windows-native builds/runs, native helper, canary/Task 8, hosted service, and every merge/push/deploy. A browser gate here is a real headless Chrome on this build host, not device acceptance.

## Review Focus

These five inputs are what the spec implies but the current console happy path never exercises. Each is pinned by a named test in its owning task.

- A response is lost after `runs.exec` and the operator presses the form again → the same idempotency key is reused and the page offers "Check status" instead of a blind retry → T3 `a_second_submit_reuses_the_same_key_within_one_attempt`, T4 `an_outcome_unknown_answer_offers_a_status_check_not_a_retry`, T9 browser-gate recovery case.
- The status read is refused (`no_such_run`, device offline, tool not covered) → an honest refusal with a next action, never an empty success or a fabricated exit → T1 `an_accepted_run_is_not_a_finished_result`, T2 `a_no_such_run_refusal_never_becomes_an_empty_success`, T2 `a_transport_failure_is_not_a_terminal_state`.
- A replay reports `unknown` while the audit end line says `unknown_result` → the Rust live frame carries the verdict and the Activity draws a neutral "not confirmed" row, neither `ok` nor `failed` → T6 `an_unknown_run_answer_yields_the_unknown_result_verdict`, T7 `an_unknown_result_is_neither_ok_nor_failed`, T7 `the_audit_and_the_activity_agree_on_one_verdict`.
- A run's answer or a status page carries a credential-shaped argument, a host path or an output preview → no verdict, chip, detail, log or evidence file repeats it → T2 `a_status_answer_never_renders_a_command_or_output_body`, T8 `a_status_row_has_no_command_no_output_and_no_path`, T9 report scan.
- A tool answer is malformed JSON or names no run → the console does not invent a state; the Rust verdict helper and the web reader both fall back to "not confirmed" → T6 `a_malformed_run_answer_is_unknown_not_success`, T7 `a_malformed_frame_is_neither_ok_nor_failed`.

---

## File Structure

| File | Responsibility |
|---|---|
| `device/console/web/src/runFormat.ts` (modify) | Pure wire types for accept/status and the closed state vocabulary, honest sentence/chip/terminal predicates. |
| `device/console/web/src/runStatus.ts` (new) | One bounded `runs.status` reader with typed refusals; no command/output rendering. |
| `device/console/web/src/RunForm.tsx` (modify) | Per-attempt idempotency key and the manual "Check status" recovery action. |
| `device/console/web/src/runHonesty.ts` (new) | Single source of client-facing limitation copy (accepted non-durable; unknown not confirmed; `runs.get` is final). |
| `device/console/src/http.rs` (modify) | Pure `run_verdict(reply)` beside `run_body`/`run_detail`; additive `error_kind`/`outcome` on `LiveCall` and `publish_call`. |
| `device/console/web/src/liveActivity.ts`, `sessionActivity.ts`, `sessionSpine.ts` (modify) | Project the new frame fields as a distinct neutral `unknown` state; no success/failure mislabel. |
| `device/console/web/src/RunsPage.tsx` (modify) | Bounded per-run status control and honest state chip in the record/drawer. |
| `device/console/web/scripts/browser-gate.mjs` (modify), `docs/superpowers/reviews/2026-12-08-console-run-recovery.md` (new) | Real-browser recovery case and the whole-branch gate/review note. |

---

### Task 1: Run-state wire types and honest spelling

**Files:**
- Modify: `device/console/web/src/runFormat.ts:14-23` (add the new types below `RunResult`, keep every existing export byte-identical)
- Create: `device/console/web/src/runFormat.test.ts`

**Interfaces:**
- Consumes: nothing new; this task owns the vocabulary every later task uses.
- Produces: `export type RunAccept = { id: string; state: "accepted"; accepted: true }`; `export type RunStatus = { id: string; state: "running" | "succeeded" | "failed" | "unknown"; exit_code: number | null; output: string; cursor: string; next_cursor: string | null; truncated: boolean; pruned: boolean; history_recorded: boolean }`; `export type RunState = "accepted" | "running" | "succeeded" | "failed" | "unknown" | "no_such_run"`; `export function runStateOf(value: unknown): RunState` (strict validation; malformed/unknown value → `"unknown"`, never `"succeeded"`); `export function isTerminalRunState(s: RunState): boolean` (`succeeded`/`failed`/`no_such_run` only — `accepted` and `unknown` are not terminal); `export function runStateSentence(s: RunState): string` (`accepted` → "The device accepted this run; the result is not recorded yet", `unknown` → "The result is not confirmed", `no_such_run` → "No run has that id", others name the observed fact); `export function runStateChip(s: RunState): string` (`unknown`, `accepted`, `no_such_run` → neutral `chip chip-warn`; never `chip-ok`).

- [ ] **Step 1: Write the failing tests**

```ts
import { describe, expect, it } from "vitest";
import { runStateOf, runStateSentence, runStateChip, isTerminalRunState } from "./runFormat";

it("an accepted run is not a finished result", () => {
  expect(runStateOf({ id: "r1", state: "accepted", accepted: true })).toBe("accepted");
  expect(isTerminalRunState("accepted")).toBe(false);
  expect(runStateSentence("accepted")).toMatch(/not recorded/);
  expect(runStateChip("accepted")).not.toContain("chip-ok");
});
it("a replayed unknown state is not success, failure, empty or stopped", () => {
  expect(runStateOf({ id: "r1", state: "unknown", replayed: true })).toBe("unknown");
  expect(isTerminalRunState("unknown")).toBe(false);
  for (const s of ["succeeded", "completed", "failed", "exit ", "stopped"]) {
    expect(runStateSentence("unknown").toLowerCase()).not.toContain(s);
  }
});
it("a malformed answer is unknown not success", () => {
  expect(runStateOf({ id: "r1", state: "succeeded", exit_code: "0" })).toBe("unknown");
  expect(runStateOf("not json")).toBe("unknown");
});
it("no_such_run is a named state with a next action", () => {
  expect(runStateOf({ code: "no_such_run" })).toBe("no_such_run");
  expect(runStateSentence("no_such_run")).toMatch(/no run has that id/i);
});
```

- [ ] **Step 2: Run the tests to verify RED**

Run: `(cd device/console/web && npx vitest run src/runFormat.test.ts)`
Expected: FAIL — `runStateOf` is not exported.

- [ ] **Step 3: Implement the pure contract**

Validate `id` as a non-empty string, `state` against the closed set, `exit_code` as `null` or a safe integer, and the remaining fields by exact type; never coerce. Keep all six names in one `RUN_STATES` constant so sentence/chip cannot drift from the parser. No I/O, no React, no clock.

- [ ] **Step 4: Run the tests to verify GREEN**

Run: the Step 2 command, then `npm --prefix device/console/web run typecheck`.
Expected: four tests PASS; existing `runFormat` helpers unchanged.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/runFormat.ts device/console/web/src/runFormat.test.ts
git commit -m "feat(console): pin honest run states for accepts, replays and unknown results"
```

---

### Task 2: One bounded `runs.status` reader with typed refusals

**Files:**
- Create: `device/console/web/src/runStatus.ts`
- Create: `device/console/web/src/runStatus.test.ts`

**Interfaces:**
- Consumes: `callTool(grant, name, args, options) -> Promise<string>` and `ToolError` (`device/console/web/src/terminal.ts:15-43,101-150`); `RunStatus`, `RunState`, `runStateOf` from Task 1; `Grant` from `terminal.ts`.
- Produces: `export type StatusRead = { state: RunState; id: string; exit_code: number | null; truncated: boolean; pruned: boolean; history_recorded: boolean; next_action: string | null }`; `export async function readRunStatus(grant: Grant, id: string): Promise<StatusRead>`. On a device refusal whose code/name is `no_such_run` → `{state:"no_such_run", next_action:"Check the run history for another id"}`. On a `ToolError` with `delivery === "outcome_unknown"` or status 502/504 → `{state:"unknown", next_action:"Check again; do not start a new run"}`. On any other failure → `{state:"unknown", next_action:"Check the connection and retry the status read"}`. Never throws to the caller; never copies `output`, a command, an argument or a path into `StatusRead`.

- [ ] **Step 1: Write the failing tests**

```ts
vi.mock("./terminal", () => ({ callTool: vi.fn(), ToolError: /* real class shape */ }));
it("a live status answer is parsed and bounded", async () => {
  callTool.mockResolvedValue(JSON.stringify({ id: "r1", state: "succeeded", exit_code: 0,
    output: "Bearer srm_secret", cursor: "0", next_cursor: null, truncated: true,
    pruned: false, history_recorded: true }));
  const read = await readRunStatus(grant, "r1");
  expect(read.state).toBe("succeeded");
  expect(read.exit_code).toBe(0);
  expect(JSON.stringify(read)).not.toContain("srm_secret");
});
it("a no_such_run refusal never becomes an empty success", async () => { /* ToolError fromDevice code no_such_run */ });
it("a transport failure is not a terminal state", async () => { /* ToolError delivery outcome_unknown, status 502 */ });
it("a status answer never renders a command or output body", async () => { /* multiline output + arg-shaped secret */ });
```

- [ ] **Step 2: Run the tests to verify RED**

Run: `(cd device/console/web && npx vitest run src/runStatus.test.ts)`
Expected: FAIL — module absent.

- [ ] **Step 3: Implement the reader**

Parse with `JSON.parse` in a `try`, feed the result through `runStateOf` and a strict field projector; use a fixed `NEXT_ACTION` map keyed by the refusal kind, never the device's message text. Cap the read to one call per invocation (the caller owns the gate). No `console.log`, no DOM, no persistence.

- [ ] **Step 4: Run the tests to verify GREEN**

Run: the Step 2 command, then `npm --prefix device/console/web run typecheck`.
Expected: four tests PASS; `npx vitest run src/RunForm.integration.test.tsx` unchanged.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/runStatus.ts device/console/web/src/runStatus.test.ts
git commit -m "feat(console): add a bounded honest runs.status reader"
```

---

### Task 3: Per-attempt idempotency key on submit

**Files:**
- Modify: `device/console/web/src/RunForm.tsx:76-123` (`run()` handler and the `useEffect` reset at `:63-74`)
- Test: `device/console/web/src/RunForm.integration.test.tsx`

**Interfaces:**
- Consumes: `useRequestGate()` (`./requests`), the `request` object built at `RunForm.tsx:86-95`, `callTool` from Task 2's sibling module.
- Produces: one `attemptKey: string | null` in state. The `useEffect` that clears a draft on grant/offline change sets it to `null`; `run()` mints `crypto.randomUUID()` only when it is `null`, stores it, and puts it in `request.idempotency_key`. A second submit while `runningRef.current` is true still returns early (unchanged), and a retry after a refused send reuses the stored key.

- [ ] **Step 1: Write the failing tests**

```ts
it("a second submit reuses the same key within one attempt", async () => {
  // fill form, submit; assert callTool called with idempotency_key = K (stub crypto.randomUUID);
  // force a retry after a 503, submit again; assert the same K
});
it("a new request gets a new key", async () => {
  // change the command / grant, submit; assert a different idempotency_key
});
```

- [ ] **Step 2: Run the tests to verify RED**

Run: `(cd device/console/web && npx vitest run src/RunForm.integration.test.tsx -t "idempotency")`
Expected: FAIL — no `idempotency_key` in the captured request.

- [ ] **Step 3: Implement the key lifecycle**

Add `const [attemptKey, setAttemptKey] = useState<string | null>(null);` and mint in `run()` before `callTool`. Clear it in the existing reset effect and after a fully successful result (`:107-108`). Do not add a UI control: the key is an implementation fact, not a user-visible setting.

- [ ] **Step 4: Run the tests to verify GREEN**

Run: the Step 2 command, then `npm --prefix device/console/web run typecheck` and `npx vitest run src/RunForm.integration.test.tsx` (full file).
Expected: both new tests PASS; all prior form tests unchanged.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/RunForm.tsx device/console/web/src/RunForm.integration.test.tsx
git commit -m "feat(console): carry a stable idempotency key on each run attempt"
```

---

### Task 4: Manual status check after an uncertain answer

**Files:**
- Modify: `device/console/web/src/RunForm.tsx:109-123,203-245` (error branch and result panel)
- Test: `device/console/web/src/RunForm.integration.test.tsx`

**Interfaces:**
- Consumes: `readRunStatus` from Task 2; `RunResult`/`runFailure` from `runFormat.ts`/`RunForm.tsx:313-341`; `useRequestGate`; Task 3's `attemptKey`.
- Produces: an `uncertainId: string | null` derived only from `completedRun(cause.resultData)?.id` (a device-confirmed id) or a parsed id in a device answer; a `Check status` button rendered only when `uncertainId !== null` and the state is not terminal; a `statusRead: StatusRead | null` panel rendered with `runStateSentence(statusRead.state)` and `statusRead.next_action`. No success wording, no exit code, no duration and no output box for `accepted`/`unknown`.

- [ ] **Step 1: Write the failing tests**

```ts
it("an outcome_unknown answer offers a status check, not a retry", async () => {
  // callTool rejects with ToolError("...", 502, null, false, "outcome_unknown");
  // assert a "Check status" button appears and the page still says "may have run"
});
it("a succeeded status read shows the observed exit once", async () => { /* click button, mock readRunStatus */ });
it("an unknown status read never says succeeded, failed or complete", async () => { /* state unknown */ });
```

- [ ] **Step 2: Run the tests to verify RED**

Run: `(cd device/console/web && npx vitest run src/RunForm.integration.test.tsx -t "Check status")`
Expected: FAIL — button absent.

- [ ] **Step 3: Implement the recovery action**

Gate the button with a dedicated `useRequestGate()` so only one status read is in flight; on stale tickets discard the answer. Render `runStateSentence` and `next_action` only; never render `statusRead` fields as a `RunResult` (the two shapes are different). Keep `runFailure`'s existing 502/504 sentences verbatim.

- [ ] **Step 4: Run the tests to verify GREEN**

Run: the Step 2 command, then `npm --prefix device/console/web run typecheck` and `npx vitest run src/RunForm.integration.test.tsx`.
Expected: three new tests PASS; the entire form suite stays green.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/RunForm.tsx device/console/web/src/RunForm.integration.test.tsx
git commit -m "feat(console): let an operator check an uncertain run instead of retrying it"
```

---

### Task 5: One source of client-facing limitation copy

**Files:**
- Create: `device/console/web/src/runHonesty.ts`
- Create: `device/console/web/src/runHonesty.test.ts`

**Interfaces:**
- Consumes: `RunState` from Task 1.
- Produces: `export const RUN_LIMITATIONS = { accepted: "...", unknown: "...", replayed: "...", finalRecord: "..." } as const` with fixed English sentences stating: an accepted run is boot-scoped and not exit-durable; an unknown result is never success/failure/zero; a replay names the original run and has no exit code; `runs.get` on the run id is where a finished record lives; "do not run it again to find out". `export function runLimitation(s: RunState): string` maps `accepted`/`unknown`/`no_such_run` to those sentences and returns `""` for terminal observed states.

- [ ] **Step 1: Write the failing tests**

```ts
it("accepted copy says the result is not durable", () => {
  expect(runLimitation("accepted")).toMatch(/not.*durable|not.*recorded/i);
});
it("unknown copy forbids a blind retry", () => {
  expect(runLimitation("unknown")).toMatch(/do not run it again/i);
  expect(runLimitation("unknown")).not.toMatch(/succeeded|failed|exit 0/i);
});
it("a final observed result does not carry a limitation", () => {
  expect(runLimitation("succeeded")).toBe("");
  expect(runLimitation("failed")).toBe("");
});
```

- [ ] **Step 2: Run the tests to verify RED**

Run: `(cd device/console/web && npx vitest run src/runHonesty.test.ts)`
Expected: FAIL — module absent.

- [ ] **Step 3: Implement the copy constants**

All strings are `as const` with no interpolation; no command, id, path, token or output is ever inserted. Task 4 and Task 8 import these strings instead of writing new sentences.

- [ ] **Step 4: Run the tests to verify GREEN**

Run: the Step 2 command and `npm --prefix device/console/web run typecheck`.
Expected: three tests PASS.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/runHonesty.ts device/console/web/src/runHonesty.test.ts
git commit -m "feat(console): state run-limitation copy in one honest place"
```

---

### Task 6: Pure run verdict on the Rust console live edge

**Files:**
- Modify: `device/console/src/http.rs:1174-1200` (beside `run_body`/`run_detail`), `:570-592` (`LiveCall`), `:837-870` (`publish_call`)
- Test: inline `#[cfg(test)]` tests in `device/console/src/http.rs` (existing module near `:7956`)

**Interfaces:**
- Consumes: `run_body(&Reply) -> Option<&Map<String, Value>>` and `Reply` (both in `http.rs`); `serde_json::json!`.
- Produces: `fn run_verdict(reply: &Reply) -> Option<(&'static str, &'static str)>` returning `(error_kind, outcome)` for a `runs.exec` answer only: a JSON body with `state == "unknown"` or no exit fact → `("unknown_result", "not confirmed")`; an observed `exit_code == 0` → `(none-sentinel, "exit 0")`; any other observed exit → `("executed_failure", "exit <n>")` capped by the existing outcome bound; a malformed/non-run body → `None`. Add `error_kind: Option<&'static str>` and `outcome: Option<&'static str>` to `LiveCall`, both `None` except when `run_verdict` supplies them, and include them as additive keys in the `publish_call` `json!` event. `detail`, `status`, `ok` and every other field stay byte-identical.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn an_unknown_run_answer_yields_the_unknown_result_verdict() { /* Reply::Result with {"id":"r","state":"unknown","replayed":true} => Some(("unknown_result","not confirmed")) */ }
#[test] fn a_malformed_run_answer_is_unknown_not_success() { /* non-JSON text and a body with exit_code:"0" => unknown_result, never ok */ }
#[test] fn a_non_runs_tool_answer_has_no_verdict_fields() { /* files.read answer => None */ }
```

- [ ] **Step 2: Run the tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 run_verdict`
Expected: compile FAIL — `run_verdict` absent.

- [ ] **Step 3: Implement the helper and frame fields**

Use the existing `run_body` seam; never parse a tool answer with `from_str` outside it. `outcome` is a fixed phrase derived from the observed fact, not the answer text. Keep `ok` as the transport fact the audit already records; the new `error_kind` is the device verdict, and the web page (Task 7) decides which one draws the row.

- [ ] **Step 4: Run the tests to verify GREEN**

Run: the Step 2 command, then `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2` and `cargo clippy --manifest-path device/Cargo.toml -p summrise-console --all-targets --offline -j 2 -- -D warnings`.
Expected: three new tests PASS; all console tests green; clippy clean.

- [ ] **Step 5: Commit**

```bash
git add device/console/src/http.rs
git commit -m "feat(console): carry the device run verdict on the live event frame"
```

---

### Task 7: Draw `unknown` distinctly on Activity

**Files:**
- Modify: `device/console/web/src/liveActivity.ts:181-200,317-327` (frame type + event→row), `sessionActivity.ts:46,211,220-255`, `sessionSpine.ts:25,167,185,220`
- Test: `device/console/web/src/sessionActivity.test.ts`, `sessionSpine.test.ts`, `liveActivity.test.ts`

**Interfaces:**
- Consumes: Task 6's additive `error_kind`/`outcome` frame fields; existing `LiveLine`, `SessionRow`, `SpineOutcome` types.
- Produces: `LiveLine.error_kind?: string`; `SessionRow["tone"]` gains `"unknown"`; `SpineOutcome` gains `"unknown_result"` (distinct from `"failed"` and `"ok"`); `toneOf` and `outcomeOf` check `error_kind === "unknown_result"` **before** the `ok === false || status >= 400` rule and return the neutral state; `run_failed`/`executed_failure` keep `failed`; every other tool's row is unchanged.

- [ ] **Step 1: Write the failing tests**

```ts
it("an unknown result is neither ok nor failed", () => {
  const line = line({ tool: "runs.exec", ok: true, error_kind: "unknown_result" });
  expect(toneOf(line)).toBe("unknown");
  expect(outcomeOf(line)).toBe("unknown_result");
});
it("the audit and the activity agree on one verdict", () => { /* error_kind run_failed => failed, unknown_result => neutral */ });
it("a malformed frame is neither ok nor failed", () => { /* error_kind unknown_result + status 200 */ });
it("a non-runs tool row keeps its old tone", () => { /* files.read ok:false => failed */ });
```

- [ ] **Step 2: Run the tests to verify RED**

Run: `(cd device/console/web && npx vitest run src/sessionActivity.test.ts src/sessionSpine.test.ts src/liveActivity.test.ts -t "unknown")`
Expected: FAIL — `toneOf` still returns `ok`/`failed`.

- [ ] **Step 3: Implement the neutral state**

Add the new union members first, then the guard in `toneOf`/`outcomeOf`; extend `liveActivity`'s event→row projection with the two additive fields (same allow-list discipline, no payload relay). The Activity rail draws the neutral tone with existing warning styling — no new CSS, no new layout preset.

- [ ] **Step 4: Run the tests to verify GREEN**

Run: the Step 2 command (without `-t`), then `npm --prefix device/console/web run typecheck` and `npx vitest run src/ActivityTimeline.test.tsx`.
Expected: all four new tests PASS; the Activity suite unchanged.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/liveActivity.ts device/console/web/src/sessionActivity.ts device/console/web/src/sessionSpine.ts device/console/web/src/sessionActivity.test.ts device/console/web/src/sessionSpine.test.ts device/console/web/src/liveActivity.test.ts
git commit -m "feat(console): render unknown run outcomes as unconfirmed, not failed"
```

---

### Task 8: Bounded status control on the Runs page

**Files:**
- Modify: `device/console/web/src/RunsPage.tsx:34-80,190-260` (state, detail panel)
- Test: `device/console/web/src/RunsPage.test.tsx`

**Interfaces:**
- Consumes: `readRunStatus` (Task 2), `runStateSentence`/`runStateChip`/`isTerminalRunState` (Task 1), `runLimitation` (Task 5), Task 7's neutral chip vocabulary.
- Produces: a `Check status` button on the opened record (`detail`), gated by a dedicated `useRequestGate()`; a status panel showing state sentence, `next_action` and the limitation copy; no auto-poll, no retry button, no output box, no exit code for a non-terminal state. Existing `runs.list`/`runs.get` rows and `focusRunId` handoff stay unchanged.

- [ ] **Step 1: Write the failing tests**

```ts
it("checking a status shows accepted without a result", async () => { /* mock readRunStatus accepted */ });
it("a status row has no command no output and no path", async () => { /* multiline command + /tmp path in fixture */ });
it("no background polling is started", async () => { /* fake timers; assert one status call after click only */ });
```

- [ ] **Step 2: Run the tests to verify RED**

Run: `(cd device/console/web && npx vitest run src/RunsPage.test.tsx -t "status")`
Expected: FAIL — button/panel absent.

- [ ] **Step 3: Implement the control**

Reuse the page's existing `useRequestGate` pattern; discard stale answers when `detailId` changes. Render only the fields from `StatusRead`; do not feed the status into `detail` (a `RunRecord` has a different shape). No `setInterval`, no `setTimeout` retry.

- [ ] **Step 4: Run the tests to verify GREEN**

Run: the Step 2 command (without `-t`), then `npm --prefix device/console/web run typecheck` and `npx vitest run src/RunsPage.test.tsx`.
Expected: three new tests PASS; full Runs page suite green.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/RunsPage.tsx device/console/web/src/RunsPage.test.tsx
git commit -m "feat(console): add a bounded run status check to the history page"
```

---

### Task 9: Real-browser gate and review note

**Files:**
- Modify: `device/console/web/scripts/browser-gate.mjs` (add one recovery fixture case beside the `runs.exec` case near `:3582`)
- Create: `docs/superpowers/reviews/2026-12-08-console-run-recovery.md`
- Test: the note itself and the whole-branch gate below

**Interfaces:**
- Consumes: all eight prior tasks; no new production symbol.
- Produces: a review note with the five Review Focus verdicts named tests, exact commands/exit codes/counts, the `unexecuted` list and carry-forward (the 512-row dedupe residual from Restart-safe Runs and the orphan-child/thread-fallback limitations from `RUNS-CLOSURE.md:69-73` remain unchanged and still must reach hosted rollout and client-facing text).

- [ ] **Step 1: Write the failing check — the note does not exist**

Run: `test -f docs/superpowers/reviews/2026-12-08-console-run-recovery.md`
Expected: FAIL.

- [ ] **Step 2: Run the whole-branch gate serially**

```bash
export PATH=/home/zss/.cargo/bin:$PATH
cd <worktree-root>
[ "$(ps -eo comm | grep -cE '^(cargo|rustc)$')" = 0 ]
npm --prefix device/console/web run typecheck
npm --prefix device/console/web test
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser
cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2
cargo fmt --manifest-path device/Cargo.toml -p summrise-console -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-console --all-targets --offline -j 2 -- -D warnings
node scripts/check-console-logic.mjs
node scripts/check-architecture.mjs
node --test --test-concurrency=1 scripts/*.test.mjs
git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock
```

Expected: every command exit 0; the last `git diff` empty; browser gate passes with the new uncertain-run case; no evidence file contains a token, key, command body, secret, host path or output preview. If `device/console/web/node_modules` is missing, symlink the main worktree's existing install (gitignored) before the Node/browser gates; no source or lockfile change.

- [ ] **Step 3: Write the review note**

Record each gate's actual output/counts, the five Review Focus verdicts with the named tests, and an explicit `unexecuted` list: Windows-native builds/runs, installed-device acceptance, native helper, canary/Task 8, hosted/multi-user service, and every merge/push/deploy. State plainly that an honest console row proves what the device asserted about a run — not that the command was correct, that output was complete, or that an accepted run is durable. Re-run the gate after any fix; never weaken an assertion.

- [ ] **Step 4: Verify the note**

Run: `test -f docs/superpowers/reviews/2026-12-08-console-run-recovery.md && grep -c 'unexecuted' docs/superpowers/reviews/2026-12-08-console-run-recovery.md`
Expected: exit 0 and a positive count.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/scripts/browser-gate.mjs docs/superpowers/reviews/2026-12-08-console-run-recovery.md
git commit -m "docs(console): record the run-recovery gate and honest client limits"
```

---

## Task Ordering and Dependencies

| Lane | Tasks | Rule |
|---|---|---|
| Pure web contract | T1 alone | Every later web task consumes `RunState`/`runStateOf`; no parallel companion. |
| Status reader / form / copy | T2, T3, T5 after T1; T4 after T2 + T3 | `RunForm.tsx` has one writer: T3 then T4, strictly in order. T2 and T5 are disjoint files and may run in parallel with T3. |
| Rust console edge | T6 from the start | Disjoint from all web files; one writer in `http.rs`. |
| Activity render | T7 after T6 and T1 | Needs the additive frame field and the closed state vocabulary. |
| Runs page | T8 after T2 + T5 + T7 | Disjoint file from T4; one writer. |
| Gate | T9 after all | Sole owner of the browser gate fixture and the review note; serializes every heavy command. |

Parallel start: **T1 is the exact first task.** Once T1 lands, T6 (Rust) can start immediately and T2/T3/T5 can run in parallel lanes (`runStatus.ts` / `RunForm.tsx` / `runHonesty.ts` are disjoint). Every commit is independently reviewable: a reviewer can reject the Activity tone change (T7) without disturbing the idempotency key (T3), and vice versa. No task performs merge, push, deploy or device acceptance.

## Known Risks

1. **The live event and the audit end line could disagree again.** The console's `ok` is a transport fact while the device's `error_kind` is a verdict; a second verdict path (e.g. mapping `status >= 400` to `failed` in another reader) would reintroduce the exact drill this plan closes. Mitigation: one pure `run_verdict` in Rust (T6), one `runStateOf` in the web (T1), one guard order in `toneOf`/`outcomeOf` (T7), and `the_audit_and_the_activity_agree_on_one_verdict` plus the whole-branch gate (T9).
2. **A status read could be mistaken for proof, or leak the run's body.** `runs.status` carries an `output` window; rendering it as a result, or logging it into an evidence file, would turn a recovery aid into a second output channel and a secret leak. Mitigation: T2's typed `StatusRead` drops `output` before returning, T8's `a_status_row_has_no_command_no_output_and_no_path`, and T9's report scan.
3. **Collision with the in-flight branches at integration.** Restart-safe Runs and Honest Journal Rows both change run/replay semantics at the device; a rebase could touch the same Activity sentence or browser-gate fixture. Mitigation: this plan edits no device source and no shared `runs.rs`/`mcp.rs`/`journal.rs`; it bases on the APPROVED `a7b383e1`, keeps the existing `Runs::with_live` test seam untouched, and adds only additive fields on a console-local frame. If either branch lands first, rebase and keep the replay wire shape unchanged; do not change `runs.status` or `runs.exec`.

Additional scope risks: (a) the `Check status` action is deliberately manual — polling would turn a recovery aid into an unbounded traffic source and a false "live" impression; (b) the 512-row dedupe residual and the orphan-child/thread-fallback limitations are **not** fixed here and remain carry-forward obligations; (c) Windows-native identity/device behavior, installed-device proof and hosted rollout remain `unexecuted` / operator-gated and must never be reported green; (d) an honest row proves *what the device asserted*, not command correctness or output completeness.

## Self-Review

- **Spec coverage:** the pre-hosted-rollout client-facing obligation (`RUNS-CLOSURE.md:84-86`) is covered by T1/T4/T5/T8; the explicit deferred `unknown`→`failed` label (`2026-12-07...:535`) by T6/T7; executor-confirmed id and no blind retry by T2/T3/T4; `runs.get` as the final record by T5's copy. No spec requirement was left without a task.
- **Step scan:** each step decides one thing (a named assertion, an exact signature/field, or a command with expected output); no "handle edge cases" or transcription of a body where the signature and test determine it.
- **Type consistency:** `RunState`, `RunAccept`, `RunStatus`, `StatusRead`, `runStateOf`, `readRunStatus`, `runLimitation`, `run_verdict`, `error_kind`, `outcome`, `tone: "unknown"`, `SpineOutcome: "unknown_result"` are spelled identically in every task that consumes them.
- **Review Focus:** all five input classes have a named owning test (T1/T2/T3/T4/T6/T7/T8/T9), none left to the whole-branch gate alone.
- **Proportion:** the plan is longer than the console delta because it pins names and commands, not because it writes the implementation; bodies are given only where a signature and test leave a choice (the copy strings, the frame projection order).
