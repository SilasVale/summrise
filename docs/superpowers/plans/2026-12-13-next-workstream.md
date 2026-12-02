# Client-Facing Run Limits — One Honest Disclosure Across Tool Guide and Console Surfaces Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Carry the mandatory run-limitation warning out of the closeout docs and into text a client actually reads — the MCP tool guide/description and the console's run form, run-history page and browser gate — from one exact-string contract, without changing any tool census, schema, durable row or wire shape.

**Architecture:** One small JSON contract (`device/run-limits/v1.json`) holds the authoritative sentences, including two explicitly-named variants for facts that the in-flight Restart-safe and Exit-Durable branches change. A Node gate (`scripts/check-run-limits.mjs`, modelled on `scripts/check-activity-contract.mjs`) resolves the variant from files present at the execution base and proves byte-exact parity between the contract, the Rust capability declaration and the TypeScript copy module. The console surfaces then render that one copy module instead of writing their own caveat sentences; the MCP wire pins the additive sentence without adding a tool or a schema field.

**Tech Stack:** Rust 1.98.1 (`summrise-core`, `summrise-device`), TypeScript/React 19 (`device/console/web`), vitest + `tsc --noEmit`, `node:test` for script gates, real headless Chrome browser gate on this Linux build host, cargo gates with `--offline -j 2` (never `--release`).

**Spec / authoritative inputs (read these with the plan):**
- `.superpowers/sdd/RUNS-CLOSURE.md:66-86` — the nine carry-forwards and the verbatim mandatory warning at `:69-71`; `:73` thread fallback; `:84-86` pre-hosted-rollout obligation.
- `.superpowers/sdd/final-review-console-runs.md:159-177`, especially `:172-173`: "T5's copy is NOT sufficient … the verbatim warning above must be delivered by a separate hosted/client-facing text task."
- `.superpowers/sdd/JOURNAL-CLOSURE.md:117-127` — Journal explicitly does not discharge the obligation.
- `.superpowers/sdd/RECEIPTS-CLOSURE.md:93-104` — a parallel pre-hosted-rollout list; receipt/UI integration is out of this plan.
- `.superpowers/sdd/CONSOLE-RUNS-CLOSURE.md:71-77` — the client-facing half is only four fixed strings today.
- `docs/superpowers/specs/2026-11-23-user-first-product-direction.md:77` and `docs/superpowers/plans/2026-11-23-user-first-product-roadmap.md:21,79-83,112` — accepted/running work needs its own visible state; no promise of automatic undo.

**Status:** planned, not implemented. **Execution base:** `.superpowers/worktrees/console-run-recovery` tip `cd188f1b` (`feat/console-run-recovery`, APPROVED, unpushed/unmerged) — the only available head that already has the four `RUN_LIMITATIONS` strings, the bounded `runs.status` reader and the browser-gate recovery legs. Work in a **fresh** worktree (e.g. `.superpowers/worktrees/client-run-limits`, branch `feat/client-run-limits`, base `cd188f1b`). Do not work in the dirty main worktree (`main` is `8a6092cf` with unrelated WIP) or in any other agent's worktree.

**Rebase rule (mandatory, because the five named branches close after this plan is written):** if the execution base already contains `device/device/src/runs_dedupe.rs` (Restart-safe Runs) or `device/device/src/runs_pending.rs` / `runs_exit.rs` (Exit-Durable Runs), the resolver in T1 selects the `durable512` / `supervisor` / `typedRefusal` variants; otherwise it selects `bootScoped64` / `detached` / `threadFallback`. **Never ship a sentence that the code at your base contradicts.** If a rebase changes any other fact asserted by the fixture, update that fixture string in T1, re-run every parity gate, and record the old→new clause with `file:line` evidence in T7. No merge, push, deploy, canary, device contact, installed-device acceptance or hosted step is part of this plan.

## Global Constraints

- **Operator-gated NO-GO, never agent work:** canary / Task 8, installed-device and Windows-native acceptance, native helper on a device, merge into `main`, push, deploy/upgrade/release, hosted rollout and any Cloudflare/real-edge change. Approval of a branch is never integration authorization (`.superpowers/sdd/2026-12-02-integration-readiness.md:7-9`).
- **Honesty invariant:** unknown is never success; no claim without an observed fact; `accepted` is never a durable result; `interrupted`/`unknown` carries no exit code; an honest row proves only what the device asserted, not command correctness or output completeness.
- **Copy discipline:** every limitation sentence is a fixed literal in `device/run-limits/v1.json`; no interpolation of command, argument, run id, host path, token, key, secret, output or pid. No sentence says "sandbox", "succeeded", "exit 0", "completed", "undone" or "automatically stopped" as a promise.
- **Additive only:** no new MCP tool or schema field, no change to the 57-tool census, the 14-verb activity contract, `runs.jsonl` / `runs.1.jsonl` / dedupe / pending row shapes, signatures, grants, registry, or any refusal vocabulary. A change to the *text* of `GUIDE` and a `ToolDef.description` is allowed; adding a property to a JSON schema is not.
- **One source:** all clients render the sentences from the resolved fixture; no surface invents a second caveat. The parity gate is authoritative and must fail when any copy diverges.
- **Shared-host resource discipline:** before each cargo block require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; `export PATH=/home/zss/.cargo/bin:$PATH`; cargo only `--offline -j 2`, never `--release`, one cargo process at a time; Node runs with `--test-concurrency=1`; use fresh output dirs. The guard may be >0 because sibling agents build; record the observed value, never relax the criterion to hide it.
- **No secrets in evidence:** logs, notes and reports record counts, exit codes, paths and tool names only — never a token, key, seed, command body, output preview or run id value.
- **TDD:** every task writes and runs a failing test before implementation; each task ends with a fresh independent reviewer gate from a pristine `git archive <sha>` snapshot; findings get a fix commit and the whole gate re-runs. No assertion, fixture or retry threshold may be weakened to obtain green.
- **Accepted-with-disclosure class:** the whole-suite `node --test --test-concurrency=1 scripts/*.test.mjs` is known to exit 1 under host load from pre-existing `owned Chromium required signal fallback` teardown races in untouched `scripts/device-ui-browser.test.mjs` (`.superpowers/sdd/JOURNAL-CLOSURE.md:86-100`, `CONSOLE-RUNS-CLOSURE.md:55`). Report it honestly with counts and the untouched-file diff; never call it green without a full-block pass, and never disable the file.
- **Windows and device surfaces stay `unexecuted`**; the real-Chrome gate is a headless binary on this build host, not device acceptance.

## Review Focus

Five failure modes the spec implies but the current code never exercises. Each gets its pinning test in the owning task; an adversarial reviewer must try to falsify each one from a pristine snapshot.

1. **A client that only reads `tools/list` never sees the limitation.** Reasonable expectation: the runs capability's own description states that `accepted` is not durable and that a replay carries no exit fact. Pin: T2 `a_runs_description_carries_the_resolved_limit_sentences` and T6 real-wire `the_runs_exec_description_on_the_wire_carries_the_limit_sentences`.
2. **The user who presses "Check status" in the run form sees a state sentence but no caveat.** Reasonable expectation: an `accepted`/`unknown` status answer shows the resolved limitation detail and no exit/duration/output from an earlier run. Pin: T4 `an_accepted_status_in_the_run_form_shows_the_full_limitation`.
3. **Docs and UI copy drift apart after a rebase.** Reasonable expectation: a one-word mutation in either the Rust declaration or the TS copy fails the parity gate. Pin: T1 `a_mutated_rust_sentence_is_refused` and `a_mutated_typescript_sentence_is_refused` (independent RED probes on a copied fixture).
4. **A superseded fact is shipped as if still true.** Reasonable expectation: the variant selected matches the files present at the base — a durable dedupe ledger cannot be described as 64 boot-scoped entries, and a supervisor cannot be described as having no join path. Pin: T1 `the_selected_variant_matches_the_files_on_disk` plus T7 clause table verified against base code.
5. **The disclosure becomes a second output channel or a blind-retry instruction.** Reasonable expectation: no sentence contains a secret/path/command shape, and the recovery button still makes exactly one bounded `runs.status` read. Pin: T1 `no_sentence_echoes_a_secret_path_or_command` and T5 browser-gate assertion `statusReads === 1` with the neutral chip unchanged (`device/console/web/scripts/browser-gate.mjs:5308,5320-5321`).

---

## Workstream choice and evidence

Picked direction **(a), client-facing limitation text**, as the highest real product value now.

- It is the only obligation that all five recent closures say is **owed before new-user paths** and explicitly **not discharged**: `final-review-console-runs.md:172-173`, `JOURNAL-CLOSURE.md:117-127`, `RUNS-CLOSURE.md:84-86`.
- The two code-bearing carry-forwards are being closed on device branches (Restart-safe at `runs_dedupe.rs:152-161`, Exit-Durable at `runs_pending.rs`/`runs_exit.rs`), but neither branch changes any client surface: the Exit-Durable plan's own constraints say "no console surface" (`2026-12-11-next-workstream.md:47`), and Restart-safe says "no console/panel/UI change" (`2026-12-06-next-workstream.md:7`). After they close, the client half is still missing.
- Real gap in the current client surface: `runHonesty.ts:12-25` has four short strings; `RunsPage.tsx:498-499` renders only `runLimitation(status.state)`; `RunForm.tsx:284-293` renders the status card with **no** limitation at all. The MCP declaration at `device/core/src/capabilities/runs.rs:14,24` has no caveat sentence.
- Not chosen: UI receipt verification (direction b) remains gated on installed-device issuance and needs its own secret-handling design (`RECEIPTS-CLOSURE.md:97-101`); a gate harness (direction c) is infrastructure, not the honesty surface users meet; ordered-key verb hardening and the legacy `Runs::exec` wrapper are small cleanups, not pre-new-user obligations.

## File structure (decisions locked here)

- **Create** `device/run-limits/v1.json` — the one contract: four stable sentences, three variant groups, provenance excerpt.
- **Create** `scripts/check-run-limits.mjs` + `scripts/check-run-limits.test.mjs` — resolver, parity gate, mutation-proofed `node:test` suite.
- **Modify** `device/core/src/capabilities/runs.rs:14,24` — append the resolved limitation sentences to `GUIDE` and to `runs.exec`'s `description`; no schema change.
- **Modify** `device/console/web/src/runHonesty.ts` and `runHonesty.test.ts` — add `RUN_LIMIT_DETAILS` and `runLimitDetail(...)` with exact literals from the resolved fixture.
- **Modify** `device/console/web/src/RunForm.tsx:284-293` and `RunForm.integration.test.tsx:197` — status-card disclosure.
- **Modify** `device/console/web/src/RunsPage.tsx:488-500` and `RunsPage.test.tsx:763,901-953`, plus `device/console/web/scripts/browser-gate.mjs:593,1011-1015,5308,5320-5321` — history-page disclosure and real-browser proof.
- **Modify** `device/device/src/mcp.rs` beside `the_tool_list_is_exactly_the_registrys_tools` (`:3312`) — real-wire additive-description witness.
- **Create** `docs/superpowers/reviews/2026-12-13-client-facing-run-limits.md` — committed gate note with the verbatim clause table, `unexecuted` list and carry-forwards.

---

### Task 1: The exact-string contract and its mutation-proofed gate

**Files:**
- Create: `device/run-limits/v1.json`
- Create: `scripts/check-run-limits.mjs`
- Test: `scripts/check-run-limits.test.mjs`

**Interfaces:**
- Consumes: none. It reads `device/core/src/capabilities/runs.rs` and `device/console/web/src/runHonesty.ts` (both present at the base) and the presence/absence of `device/device/src/runs_dedupe.rs`, `runs_pending.rs`, `runs_exit.rs`.
- Produces: `loadContract({root}) -> {stable, variants, source}`; `resolveSentences({root}) -> {accepted, unknown, replayed, finalRecord, dedupe, exit, worker, selection: {dedupe, exit, worker}}`; `checkRunLimits({root}) -> {sentences, rustOk, tsOk, leaks, selection}`. Later tasks consume only the resolved sentence literals and the exported checker.

Fixture shape (write exactly these literals; `"source"` records the provenance excerpt from `RUNS-CLOSURE.md:69-73` and is **not** rendered to clients):

```json
{
  "schema": 1,
  "stable": {
    "accepted": "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row.",
    "unknown": "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead.",
    "replayed": "A replay names the original run but carries no exit code; it is not a new result and adds no exit fact.",
    "finalRecord": "A finished record lives in runs.get on this run id; until you see that row, nothing here is a durable result."
  },
  "variants": {
    "dedupe": {
      "bootScoped64": "Dedupe is held in 64 boot-scoped memory entries: a device restart or eviction of the oldest key discards it, and a lost-response retry can start a second process with side effects.",
      "durable512": "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects."
    },
    "exit": {
      "detached": "This accepted run is owned by a detached worker that device shutdown does not join. If the device exits between accept and reap, the terminal live state and the durable runs.jsonl row are not guaranteed to be written; on Linux the child may be reparented to init and outlive the device, and on Windows device exit does not kill it.",
      "supervisor": "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone."
    },
    "worker": {
      "threadFallback": "If the worker thread cannot be created, the device reaps the command synchronously through the same finish seam, so an accurate wait:false answer can still block under resource pressure.",
      "typedRefusal": "If the worker thread cannot be created, the device stops the child and refuses the call; no accepted answer is returned without an owning worker."
    }
  },
  "source": "verbatim excerpt recorded from .superpowers/sdd/RUNS-CLOSURE.md:69-73; provenance only, never rendered"
}
```

Selection rule: `runs_dedupe.rs` present → `dedupe = durable512`, else `bootScoped64`; `runs_pending.rs` present → `exit = supervisor`, `worker = typedRefusal`, else `detached` / `threadFallback`. The gate must refuse an explicit selection that disagrees with the files on disk (this is Review Focus 4).

- [ ] **Step 1: Write the failing `node:test` tests first**

In `scripts/check-run-limits.test.mjs`, following the copied-fixture pattern of `scripts/check-activity-contract.test.mjs:49-57`: `the_selected_variant_matches_the_files_on_disk`, `no_sentence_echoes_a_secret_path_or_command`, `a_mutated_rust_sentence_is_refused`, `a_mutated_typescript_sentence_is_refused`, `an_empty_or_extra_key_is_refused`, `check_run_limits_reports_the_resolved_sentences`. Mutate only in a temp copy; assert `checkRunLimits` throws with a message naming the diverging surface.

- [ ] **Step 2: Run them to verify RED**

Run: `node --test --test-concurrency=1 scripts/check-run-limits.test.mjs`
Expected: FAIL — module absent (exit 1).

- [ ] **Step 3: Implement the contract loader, resolver and checker**

`checkRunLimits` asserts: fixture `schema === 1`; exact key sets (four stable, three variant groups of exactly two); every value is a non-empty one-line literal with no `{}`/`%s`/backtick interpolation; forbidden shapes in any value: `/home/`, `/tmp/`, `C:\`, `Bearer `, `srm_`, `token=`, `secret=`, `rm -`, `sudo `, `$(`, backtick, and the success words `succeeded`, `exit 0`, `completed`, `sandbox`, `undone` (the one literal that explicitly denies an undone claim is allowed only as `not undone`). Resolve the variant from the filesystem, then require each resolved sentence to appear **byte-for-byte** in both `runs.rs` and `runHonesty.ts`. Print `run limits: <n> sentences, variants dedupe=<x> exit=<y> worker=<z>` and exit 0 only when everything holds. No network, clock or environment access.

- [ ] **Step 4: Run the tests and the gate to verify GREEN**

Run: `node --test --test-concurrency=1 scripts/check-run-limits.test.mjs`
Expected: PASS — record the actual count (target **6 tests / 6 pass / 0 fail**), exit 0.
Run: `node scripts/check-run-limits.mjs`
Expected: exit 0, the summary line with the resolved variants; on the stated base `dedupe=bootScoped64 exit=detached worker=threadFallback`.

- [ ] **Step 5: Commit**

```bash
git add device/run-limits/v1.json scripts/check-run-limits.mjs scripts/check-run-limits.test.mjs
git commit -m "test(runs): pin one exact-string client limitation contract"
```

---

### Task 2: The limitation sentences on the MCP tool declaration

**Files:**
- Modify: `device/core/src/capabilities/runs.rs:14` (`GUIDE`), `:24` (`runs.exec` `description`), `:17-40` (`CAPABILITY`)
- Test: inline `#[cfg(test)] mod tests` at the end of `device/core/src/capabilities/runs.rs` (the file has no test module today)

**Interfaces:**
- Consumes: the resolved literals from Task 1's fixture (four stable + three selected variants).
- Produces: `pub const LIMITATION_SENTENCES: &[&str]` in `device/core/src/capabilities/runs.rs`, concatenated into `GUIDE` and into the `runs.exec` `description` — no new `ToolDef`, no schema property, no registry/census change.

- [ ] **Step 1: Write the failing Rust test**

`a_runs_description_carries_the_resolved_limit_sentences`: assert every resolved sentence is a substring of `CAPABILITY.guide` and that at least the `accepted`, `unknown`, `dedupe` and `exit` sentences are substrings of the `runs.exec` `ToolDef.description` found by name in `CAPABILITY.tools`; assert `CAPABILITY.tools.len() == 3` (base) or `4` if `runs.status` is present at your base, and that `exec_schema().properties` has no limitation key.

- [ ] **Step 2: Run it to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-core --lib --offline -j 2 a_runs_description`
Expected: compile FAIL (`LIMITATION_SENTENCES` absent) or assertion FAIL on missing substrings.

- [ ] **Step 3: Implement the additive declaration text**

Define `LIMITATION_SENTENCES` with exactly the seven resolved literals selected in T1, each written as one **contiguous single-line string literal** so the parity gate can match it byte-for-byte in the source. Append them to `GUIDE` as one new sentence-led paragraph ("Client limits: …") and to the `runs.exec` description as a shorter paragraph containing at least the four sentences named in the test; `concat!` of the existing literals is acceptable. No interpolation, no `include_str!` of a path outside the crate, no schema change. Do not edit `device/core/src/registry.rs`.

- [ ] **Step 4: Run the core and parity gates**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2`
Expected: PASS, 0 failed (base record was 134 passed / 0 / 0; record the actual count at your base).
Run: `node scripts/check-run-limits.mjs`
Expected: exit 0 — Rust parity is now real, not vacuous.

- [ ] **Step 5: Commit**

```bash
git add device/core/src/capabilities/runs.rs
git commit -m "feat(runs): state client limitations in the runs tool declaration"
```

---

### Task 3: One TypeScript copy module for the same sentences

**Files:**
- Modify: `device/console/web/src/runHonesty.ts:12-45` (keep `RUN_LIMITATIONS` and `runLimitation` byte-identical)
- Test: `device/console/web/src/runHonesty.test.ts:4-44` (append, do not rewrite existing cases)

**Interfaces:**
- Consumes: Task 1's resolved literals; `RunState` from `./runFormat`.
- Produces: `export const RUN_LIMIT_DETAILS: { accepted: string; unknown: string; replayed: string; finalRecord: string; dedupe: string; exit: string; worker: string }` (seven literals); `export function runLimitDetail(s: RunState): string` returning `""` for observed terminal states (`succeeded`, `failed`) and otherwise joining, in fixed order with one space between: the stable sentence chosen by the **same mapping as `runLimitation`** (`accepted`→`accepted`, `unknown`→`unknown`, `no_such_run`→`finalRecord`, `running`→none), then `replayed` **only when `s === "unknown"`**, then `dedupe`, `exit`, `worker`.

- [ ] **Step 1: Write the failing vitest cases**

`the_details_are_the_exact_contract_sentences` (assert each `RUN_LIMIT_DETAILS[key]` equals the literal in the fixture, read with `readFileSync` from `../../../../device/run-limits/v1.json` — adjust the relative path from the test file and keep it a literal), `a_terminal_result_carries_no_detail` (`runLimitDetail("succeeded") === ""`), `detail_never_borrows_an_exit_or_a_retry_instruction` (join of all details has no `exit 0`; the phrase `run it again` appears only inside the existing `unknown` stable sentence).

- [ ] **Step 2: Run them to verify RED**

Run: `cd device/console/web && npx vitest run src/runHonesty.test.ts`
Expected: FAIL — `RUN_LIMIT_DETAILS` absent.

- [ ] **Step 3: Implement the copy constants and the pure selector**

Add the seven `as const` literals (four already in the base file, three selected variants) and the one selector function. No interpolation; `runLimitDetail` never reads the clock, network or DOM.

- [ ] **Step 4: Run the web gates and the parity gate**

Run: `cd device/console/web && npx vitest run src/runHonesty.test.ts && npm run typecheck`
Expected: focused tests PASS, `tsc --noEmit` clean.
Run: `node scripts/check-run-limits.mjs`
Expected: exit 0 (TypeScript parity now real).

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/runHonesty.ts device/console/web/src/runHonesty.test.ts
git commit -m "feat(console): render one exact run-limitation contract in the web"
```

---

### Task 4: The disclosure in the run form's status card (the real current gap)

**Files:**
- Modify: `device/console/web/src/RunForm.tsx:284-293` (the `{statusRead && … <section className="card runs-status">}` block)
- Test: `device/console/web/src/RunForm.integration.test.tsx:197` (`describe("Check status after an uncertain answer")`)

**Interfaces:**
- Consumes: `runLimitDetail` from Task 3; `RunState` from `runFormat.ts`; existing `statusRead`, `runStateSentence`, `checkStatus` (`RunForm.tsx:167-183`).
- Produces: no new export; the status card renders one `<p className="hint" data-run-limit="form">` with the resolved detail for non-terminal states, and renders no detail when `isTerminalRunState(statusRead.state)`.

- [ ] **Step 1: Write the failing component test**

`an_accepted_status_in_the_run_form_shows_the_full_limitation`: drive an uncertain `runs.exec` answer → one "Check status" press returns `{state:"accepted"}`; assert the status card contains `RUN_LIMIT_DETAILS.accepted` and all three variant sentences, that no `Observed exit`/duration/output box is present, and that the button made exactly one `runs.status` call. Add the symmetric `a_terminal_status_in_the_run_form_shows_no_detail`.

- [ ] **Step 2: Run it to verify RED**

Run: `cd device/console/web && npx vitest run src/RunForm.integration.test.tsx -t 'limitation|no_detail'`
Expected: FAIL — no detail paragraph in the status card.

- [ ] **Step 3: Wire the one paragraph**

Inside the status card after `next_action`, render `{!isTerminalRunState(statusRead.state) && <p className="hint" data-run-limit="form">{runLimitDetail(statusRead.state)}</p>}`. Do not change the form's request shape, the gate in `checkStatus`, `runFailure`, or `uncertainIdOf`; "Check status" stays manual and one-read-per-press.

- [ ] **Step 4: Run the form gates**

Run: `cd device/console/web && npx vitest run src/RunForm.integration.test.tsx && npm run typecheck`
Expected: all PASS (base had 92 files / 1907 tests for the full suite; record the actual full count in T7).

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/RunForm.tsx device/console/web/src/RunForm.integration.test.tsx
git commit -m "feat(console): show run limitations on the recovery status card"
```

---

### Task 5: The disclosure on the Runs page and in the real-browser gate

**Files:**
- Modify: `device/console/web/src/RunsPage.tsx:488-500` (the `{status && … <section className="runs-status">}` block)
- Test: `device/console/web/src/RunsPage.test.tsx:763,901-953`
- Modify: `device/console/web/scripts/browser-gate.mjs:593,1011-1015,5308,5320-5321` (extend the existing recovery leg, no new gate file)

**Interfaces:**
- Consumes: `runLimitDetail` (T3); existing `runLimitation`, `runStateSentence`, `statusReads` counter.
- Produces: one `<p className="hint" data-run-limit="history">` for non-terminal states; two new `step(...)` assertions in the existing browser gate (record the resulting total step count, base was **283**).

- [ ] **Step 1: Write the failing page test**

`the_history_status_card_shows_the_same_full_limitation`: draw with an accepted status read; assert the `data-run-limit="history"` paragraph equals `runLimitDetail("accepted")`, that it equals `RUN_LIMIT_DETAILS.accepted` plus the three variants in fixed order, and that `Observed exit` is absent. Add `a_terminal_history_row_has_no_detail`.

- [ ] **Step 2: Run it to verify RED**

Run: `cd device/console/web && npx vitest run src/RunsPage.test.tsx -t 'full_limitation|no_detail'`
Expected: FAIL — no detail paragraph on the history page.

- [ ] **Step 3: Wire the paragraph and the browser assertions**

Render the same guarded paragraph after the existing `runLimitation(status.state)` hint so the short sentence and the full disclosure are both present. In `browser-gate.mjs`, extend the recovery leg at the two located sites: after the neutral `chip-warn` check, require exactly one `[data-run-limit="history"]` whose text contains the `accepted`/`unknown` stable sentence and the selected `dedupe`/`exit`/`worker` sentences, and still require `statusReads === 1`, no `Observed exit`, and no token/command value in the DOM. Do not change the fixture increment at `:1015`.

- [ ] **Step 4: Run unit, typecheck and real-browser gates**

Run: `cd device/console/web && npx vitest run src/RunsPage.test.tsx && npm run typecheck && npm test`
Expected: all PASS; record the actual file/test count (do not copy 92/1907 without observing it).
Run: `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser`
Expected: PASS at 390 and 1280; record the actual step count and both new assertions `ok`. A teardown race on an untouched file must be disclosed, not hidden by weakening a wait.

- [ ] **Step 5: Commit**

```bash
git add device/console/web/src/RunsPage.tsx device/console/web/src/RunsPage.test.tsx device/console/web/scripts/browser-gate.mjs
git commit -m "feat(console): show run limitations in history and the browser gate"
```

---

### Task 6: Real-wire witness in `tools/list`

**Files:**
- Modify: `device/device/src/mcp.rs` beside `the_tool_list_is_exactly_the_registrys_tools` (`:3312-3330`, which already requests `tools/list` through `Client::authorized`)
- Test: new `#[tokio::test]` in the same `mod tests`

**Interfaces:**
- Consumes: `LIMITATION_SENTENCES` from `summrise_core::capabilities::runs` (Task 2); the existing test client and `message_json` helper at `mcp.rs:3298-3306`.
- Produces: no wire change; a regression witness that the served `runs.exec` description contains the resolved sentences, that the tool count and schema keys are unchanged, and that capability `guide()` text contains them too.

- [ ] **Step 1: Write the failing wire test**

`the_runs_exec_description_on_the_wire_carries_the_limit_sentences`: request `tools/list` over the loopback test server, find the `runs.exec` tool, assert its `description` contains every resolved sentence assigned to that description in T2's test, assert `annotations.destructiveHint === true`, and assert `inputSchema` has no new property name. Also assert `summrise_core::registry::guide()` contains the `accepted` and `dedupe` sentences.

- [ ] **Step 2: Run it to verify RED (or record an honest PASS)**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 the_runs_exec_description_on_the_wire`
Expected: FAIL if the real wire lacks the sentences; if it already passes because T2 changed the declaration, keep it as the regression witness and record that honestly (do not manufacture a defect).

- [ ] **Step 3: Minimal change only on failure**

If the wire does not carry the declaration text, fix the declaration-to-wire projection in `device/device/src/mcp.rs` only; do not add a tool, a schema property or a new field to the JSON-RPC response.

- [ ] **Step 4: Run the device gates**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs`
Expected: PASS, 0 failed (all existing run tests unchanged).
Run: `PATH=/home/zss/.cargo/bin:$PATH cargo clippy --manifest-path device/Cargo.toml -p summrise-core -p summrise-device --all-targets --offline -j 2 -- -D warnings`
Expected: exit 0, zero warnings.

- [ ] **Step 5: Commit (only if production code changed)**

```bash
git add device/device/src/mcp.rs
git commit -m "test(runs): pin the limitation sentences on the real tools/list wire"
```

If no production change was needed, commit only the test hunk with the same message and say so in the task report.

---

### Task 7: Whole-branch gate, clause table and committed review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-13-client-facing-run-limits.md` (committed on this branch)
- Create report: `.superpowers/sdd/client-run-limits-t7-report.md` (evidence ledger, not code)

**Interfaces:**
- Consumes: all T1–T6 commits, their per-task reports and the resolved fixture selection.
- Produces: a committed note with the Review Focus verdict table, the gate table with observed counts/exits, the verbatim clause coverage table, honest `unexecuted` obligations and carry-forwards.

- [ ] **Step 1: Check branch shape, base selection and resource guard**

Run: `git log --format='%h %s' cd188f1b..HEAD && git status --porcelain && ps -eo comm | grep -cE '^(cargo|rustc)$' && test -e device/device/src/runs_pending.rs; echo "pending=$?"`
Expected: only the expected task commits; clean tree; cargo count `0` before each cargo block; the `pending` result matches T1's selected variants. No merge commit, no upstream push.

- [ ] **Step 2: Run the gate blocks fresh, serialized**

```bash
PATH=/home/zss/.cargo/bin:$PATH scripts/check.sh
node scripts/check-run-limits.mjs && node --test --test-concurrency=1 scripts/check-run-limits.test.mjs && node scripts/check-activity-contract.mjs && (cd device/console/web && npm run typecheck && npm test) && node --test --test-concurrency=1 scripts/*.test.mjs; echo "full-node-exit=$?"
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2 && PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2
PATH=/home/zss/.cargo/bin:$PATH cargo fmt --manifest-path device/Cargo.toml -p summrise-core -p summrise-device -- --check && PATH=/home/zss/.cargo/bin:$PATH cargo clippy --manifest-path device/Cargo.toml -p summrise-core -p summrise-device --all-targets --offline -j 2 -- -D warnings
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser
node scripts/check-console-logic.mjs && node scripts/check-architecture.mjs
git diff --name-only cd188f1b..HEAD -- device/Cargo.toml device/Cargo.lock
```

Expected: block 1 exit 0 (13/13 steps on this base); block 2 — `check-run-limits` exit 0, focused tests 6/6, activity contract 11 fixtures/14 verbs, web typecheck clean, web tests all pass; `full-node-exit=` prints 0 only when the whole Node block is actually green, otherwise 1 **solely** from the disclosed pre-existing Chromium teardown races in untouched `scripts/device-ui-browser.test.mjs` — record exact counts and the `git diff` proof, never call it green; blocks 3–6 exit 0; the manifest/lock diff empty. Record the observed cargo guard value even when nonzero.

- [ ] **Step 3: Write the committed review note**

The note must contain: one line per Review Focus item with its pinning test, command and observed result; the task/commit table; the resolved variant and the filesystem evidence that selected it; a **verbatim clause table** mapping every clause of `RUNS-CLOSURE.md:69-73` to (i) the client-facing sentence that now carries it, or (ii) `superseded-by-base-code` with the exact `file:line` that falsifies it — never silently copy a false clause; the static-copy/privacy statement; the carry-forwards (a disclosure is not a supervisor, not a receipt, not proof the command succeeded; no `runs.cancel` is added); and the explicit `unexecuted` list: installed-device, Windows-native, native helper, canary/Task 8, hosted service, and every merge/push/deploy/release. State plainly that no device was contacted and no hosted rollout was authorized.

- [ ] **Step 4: Commit the note alone**

```bash
git add docs/superpowers/reviews/2026-12-13-client-facing-run-limits.md
git commit -m "docs(runs): record client-facing limitation gate evidence and limits"
```

- [ ] **Step 5: Honest fix loop**

If any gate fails, the fix belongs to its owning task: commit the fix there, re-run that task's focused gate, then re-run **all** of Step 2 from a fresh state. Never edit a fixture to make a failing assertion pass unless the fixture was factually wrong; if it was, record the correction with evidence in the note.

---

## Self-review (planner, against the spec)

- **Spec coverage:** `RUNS-CLOSURE.md:84-86` and `final-review-console-runs.md:172-173` → T1–T6 plus the clause table in T7. `JOURNAL-CLOSURE.md:117-127` → the note carries the unchanged obligation. Receipts' own pre-hosted list stays explicitly out of scope with a pointer.
- **Step scan:** each step writes one test, runs one command, or makes one signature/literal-driven change; no "handle edge cases" lines.
- **Type consistency:** `loadContract`, `resolveSentences`, `checkRunLimits`, `LIMITATION_SENTENCES`, `RUN_LIMIT_DETAILS`, `runLimitDetail`, `data-run-limit` keep one spelling across all tasks.
- **Review Focus:** all five lines have named tests (T1/T2/T6, T4, T1, T1/T7, T1/T5).
- **Proportion:** the plan specifies exact literals, signatures, selectors and gates; it does not write the implementations.
- **Known uncertainty, deliberately flagged:** the exact variant selected depends on which of the five in-flight branches are present at execution time. The plan does not guess; T1 resolves it from files on disk and T7 records the evidence. The whole-suite Node block may remain non-green under host load and is disclosed, never renamed green.
