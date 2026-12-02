# Honest Journal Rows Implementation Plan

> **STATUS (closeout, 2026-12-01): CODE-COMPLETE.** Branch `feat/honest-journal-rows` at TRUE FINAL HEAD `ab60792e` (base `a7b383e1`, commits T1 `ec3962bf` → T7-F1 `ab60792e`). Final whole-branch review **APPROVED** at `ab60792e` with **0 Critical / 0 High / 0 Medium / 0 Low**; GO for retaining the branch as approvable/**unpushed / unmerged**, **NO-GO** for merge/push/deploy/canary. Whole-branch gate is **PASS-with-disclosure** (all 12 gates executed and accounted for; the two full-block `node --test` exit-1 attempts are disclosed pre-existing browser-timing failures in untouched files, isolated re-run 1/0, ruled ACCEPTABLE WITH DISCLOSURE / gate-complete-not-all-green per `final-review-console-runs.md:74,78`). **Do NOT merge, push, deploy, touch a device, or perform canary / Task 8 from this workstream** — all operator-gated and unexecuted; the dedupe-eviction and orphan-child carry-forwards must reach hosted rollout and client-facing text before new-user paths. Details: `.superpowers/sdd/final-review-journal.md` (verdict, closure table, gate table), `.superpowers/sdd/JOURNAL-CLOSURE.md` (closeout), and the committed note `docs/superpowers/reviews/2026-12-07-honest-journal-rows.md` (on the unpushed branch worktree `.superpowers/worktrees/honest-journal-rows/`). Plan §38 (below) is factually wrong about the `txn.*` state-word exception and is **recorded, not edited**.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the device's own journal rows (`call.finished` / `call.denied`) carry the same honest end-line verdict the audit already uses, so a journal-only reader can never count a run whose result is unknown or failed as a successful call.

**Architecture:** `DeviceServer::execute_call` already computes an honest end-line verdict (`end_line_verdict`, `summarize_outcome`, `run_id_of`) and writes it to the device audit `end` line, but the `call.finished` bus event published beside it hard-codes `"ok": true` and carries no `error_kind`, `outcome` or `run_id`. Introduce one pure `end_line_facts` contract used by *both* surfaces, publish its fields on the outcome row, project them through the allow-listed `machine_row` reader, and make `journal.day` count failures from that single `ok`. Additive JSON fields only: no MCP tool, schema, durable-file, catalogue or dependency change.

**Tech Stack:** Rust 2021 (`summrise-device` only; `serde_json`, existing crate seams), Node 22 gate scripts (`node --test --test-concurrency=1`), real headless Chrome only as a regression gate; no new crate, no `Cargo.toml`/`Cargo.lock` change.

**Spec:**
- `.superpowers/sdd/RUNS-CLOSURE.md:75` (carry-forward item 5) — "Journal-only readers see no `outcome`/`error_kind`; adding them is an optional future enhancement, not a T7 change." **Named, open, code-shaped debt; not an operator action.**
- `.superpowers/sdd/final-review-runs.md:37,75` — the audit end line is the authoritative honesty surface (`mcp.rs:652-657,1222-1237`); a journal-only reader has no such surface today.
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:19,45-52,58-66` — priority 2 "结果未知、断线恢复、审计连续性、数据完整性"; hard constraint "不把未知结果显示为成功、空结果或已停止"; no push/merge/deploy.
- `docs/PRODUCT.md:42-43,61-65,137-145` — *Session*'s failure mode is "it said it ran it with no evidence"; pillar 3 "record and brake"; "audit completeness: calls that left a row, and calls that did not."
- Current code gap (read at base commit `a7b383e1`, not re-derived): `device/device/src/mcp.rs:1198` computes `(end_ok, end_error_kind)` and passes them to `audit_end` (`:1204-1217`), while the adjacent `call.finished` payload (`:1219-1237`) writes `"ok": true` unconditionally and no verdict fields. `end_line_verdict` (`:2405-2417`) maps `unknown` → `unknown_result` and `failed|timed_out|signalled|cancelled` → `run_failed`; `runs.status` is excluded (`:2402-2403`). `device/device/src/capabilities/journal.rs:293` computes `failed = ok != true`, so an unconfirmed replay with `ok:true` is counted as a success by `journal.day`; `machine_row` (`:393-426`) projects only `tool`/`ok`/`reason`/`door`, never `error_kind`/`outcome`/`run_id`. Existing real-MCP witnesses: `an_unknown_end_line_is_not_success` (`mcp.rs:6852`), `a_replay_end_line_is_neither_success_nor_executed_failure` (`:6950`), `journal_read_summarises_a_call_without_its_payload` (`:3862`), `journal_day_counts_the_day_by_door_and_failure` (`:8186`).

## Workstream choice and evidence

**Picked: honest device-journal rows for uncertain runs — the first *unaddressed, Linux-verifiable* honesty defect named by the Recoverable Runs closeout.**

- **Real defect, not taste.** A keyed `runs.exec` replay whose executor state is `unknown` (or a replay of a failed/timed-out run) is an `Ok(text)` answer. The device writes the audit `end` line as `ok:false, error_kind:"unknown_result"` / `"run_failed"` — but the journal row written in the same function says `"ok": true`. `journal.day` derives its per-door `failed` count from that `ok`, so an operator reading the machine's own journal sees an unconfirmed run as a successful call. This is precisely "unknown rendered as success" in the product's authoritative record, and it is *not* fixed by either in-flight workstream.
- **Named by review and genuinely open.** `RUNS-CLOSURE.md:75` records it as a future enhancement and the APPROVED final review did not reopen it. No `EndLineFacts`/`end_line_facts` symbol exists anywhere in the tree at the base commit (verified by grep), and `machine_row` projects none of the three fields.
- **Why it beats the alternatives.** Kiln V1/V1.1, Panel Stage 3/4, Helper H1, console local trust and Recoverable Runs are APPROVED with every residual explicitly ruled or routed to operator-only canary/Task 8, hosted deploy or Windows-native acceptance (`KILN-V11-CLOSURE.md:52-85`, `PANEL-STAGE3-CLOSURE.md:57-68`, `PANEL-STAGE4-CLOSURE.md:54-74`, `HELPER-H1-CLOSURE.md:38-48`, `CONSOLE-TRUST-CLOSURE.md:68-79`, `final-review-runs.md:67-79`). Verifiable Receipts (T1–T7 committed, T8 remaining) and Restart-safe Runs (T1 started) are **in flight** and must not be displaced. The other RUNS carry-forwards are smaller or not agent-work: verb-parity order (`:77`) is a two-line hardening, the legacy `Runs::exec` wrapper (`:78`) is cleanup, and the detached-worker/orphan-child decision (`:69-71`) is a hosted/supervisor design question deliberately deferred. Hosted multi-tenant isolation is out of scope (`PRODUCT.md:25-27`); merge/push/deploy/canary are OPERATOR-GATED (`2026-12-02-integration-readiness.md:7-9,168`) and appear nowhere in this plan.
- **Disjoint from both in-flight branches.** Receipts touches `core/receipt.rs`, `device/device/Cargo.toml`, `src/bin/summrise-receipt.rs`, `scripts/verify-receipt*` and `tests/receipt_*`. Restart-safe Runs touches `runs_live.rs`, `runs_dedupe.rs`, `capabilities/runs.rs` and `tests/runs_restart.rs`, and its plan explicitly declines to change `mcp.rs` end-line logic (`2026-12-06-next-workstream.md:331`). This plan touches only `mcp.rs` and `capabilities/journal.rs` plus a review note. Zero file overlap; no `Cargo.toml`/`Cargo.lock` edit, so no lockfile conflict.

## Dependency and execution precondition

Written against **`feat/recoverable-runs` TRUE FINAL HEAD `a7b383e1678229bd0dec76896994e66974d796d8`** (the APPROVED, code-complete base; the same base the Restart-safe Runs plan uses). Create a fresh worktree `.superpowers/worktrees/honest-journal-rows`, branch `feat/honest-journal-rows`, with `superpowers:using-git-worktrees` before Task 1. Do not touch `.superpowers/worktrees/restart-safe-runs`, `verifiable-receipts`, `recoverable-runs`, `panel-stage4`, `panel-stage3`, `console-trust`, any `helper-*`/`kiln-*` worktree, or the dirty main worktree. If the operator later integrates branches, rebase; keep the `Runs::with_live(&data, &root, Limits::default(), Arc::new(LiveRuns::new()))` test seam used by the existing `an_unknown_end_line_is_not_success` test — if Restart-safe Runs has landed, rebase and retain that seam for these tests; no semantic conflict is expected. **Do not merge, push, deploy, touch a device, or perform canary/Task 8 steps in this workstream.**

Shared host discipline: before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; `export PATH=/home/zss/.cargo/bin:$PATH`; `--offline -j 2`; never `--release`; run cargo with `--manifest-path device/Cargo.toml` from the worktree root; run Node with `--test-concurrency=1`. No command output, file content, token, key, seed, id or output body becomes an evidence file. Every Windows-native/device-native/installed-device/hosted case is recorded `unexecuted`, never green. Write scopes are single-owner per commit: `mcp.rs` T1 → T2 → T3 → T6 (one writer, strictly in order); `capabilities/journal.rs` T4 → T5 → T6; review note T7.

## Global Constraints

- Additive JSON fields only. No new dependency, no `Cargo.toml`/`Cargo.lock` change, no MCP tool/schema/catalogue change (57 tools, 14-verb activity contract unchanged), no change to `events.jsonl`, `runs.jsonl` or bus envelope shapes.
- One verdict source: the `ok` written on a `call.finished` row must be byte-for-byte the `ok` written on that call's audit `end` line, both produced by `end_line_facts`. No second verdict path.
- `error_kind` is a closed set of names (`unknown_result`, `run_failed`, and the existing denial kinds such as `arguments`, `refused`, `executed_failure`, `internal`, `unknown_tool`, `approval_required`); it is never a message, a command, an argument, a path, a secret, an output body or a fabricated exit code.
- `outcome` comes only from `summarize_outcome` (which returns `None` for every tool except `runs.exec`) and stays capped by `OUTCOME_SUMMARY_MAX`; `run_id` comes only from `run_id_of` (also `runs.exec`-only). Neither field may appear on any other tool's journal row.
- `runs.status` remains excluded from verdict derivation and run-id claims; its audited pair stays separate.
- A `call.finished` row with `ok:false` must never contain success wording (`success`, `succeeded`, `completed`, `done`, `exit `) or a numeric `exit_code` the device did not observe.
- Journal read bounds are unchanged: `MAX_READ_ROWS = 200`, `MAX_DAY_ROWS = 20_000`, `DAY_LOOKBACK_ROWS = 2_000`; `machine_row` still projects a fixed allow-list and never relays `payload` (only `payload_bytes`).
- Denials remain `call.denied` with `ok:false`; the new `error_kind` there mirrors the existing `reason` and never replaces it.
- Refusal sentences remain `&'static str`-derived: no raw bytes, host paths, secrets or output previews in any verdict or gate log.
- Operator-gated and unexecuted: installed-device acceptance, Windows-native builds/runs, native helper, canary/Task 8, hosted service, and any merge/push/deploy. No browser gate result is presented as device acceptance.

## Review Focus

These five inputs are what the spec implies but the current journal happy path never exercises. Each is pinned by a named test in its owning task.

- An executor-unconfirmed replay (`unknown`) is presented as a finished call → the journal row says `ok:false`, `error_kind:"unknown_result"`, and `journal.day` counts one failure, never a success → T1 `an_unknown_run_answer_has_no_success_and_no_exit`, T2 `an_unknown_replay_journal_row_is_not_a_success`, T5 `journal_day_counts_an_unknown_replay_as_a_failure`.
- A replay of a failed/timed-out run, or a malformed `runs.exec` answer → `run_failed` / `unknown_result`, no exit code and no success wording → T1 `a_failed_replay_answer_is_run_failed`, `a_malformed_runs_exec_answer_is_unknown_not_success`, T3 `a_failed_replay_journal_row_says_run_failed_without_an_exit`.
- An ordinary tool answer (e.g. `files.read` carrying a credential-shaped string) → no `outcome`, no `run_id`, no payload relay, no leak in the projected row → T1 `a_non_runs_tool_answer_has_no_outcome_or_run_id`, T3 `a_files_read_journal_row_has_no_outcome_no_run_id`, T4 `a_projected_journal_row_has_no_secret_and_no_payload`, T6 `a_journal_row_never_carries_a_command_an_arg_or_output`.
- A refusal or an unwritable/session-closed path → `call.denied` with `ok:false` and `error_kind` mirroring `reason`; no invented success and no leaked message → T6 `a_denied_journal_row_carries_the_same_error_kind_without_a_leak`.
- Cross-surface drift (audit honest, journal not) → one pure contract feeds both, and a mutation of either path is caught → T2 `the_audit_and_the_journal_agree_on_one_verdict`, T7 whole-branch gate with `cargo clippy --all-targets -- -D warnings` and `node scripts/check-activity-contract.mjs`.

---

## File Structure

| File | Responsibility |
|---|---|
| `device/device/src/mcp.rs` (modify) | `EndLineFacts` / `end_line_facts` single verdict contract; audit `end` call site; `call.finished` and `call.denied` payloads; inline real-MCP tests. |
| `device/device/src/capabilities/journal.rs` (modify) | `machine_row` allow-list projection of `error_kind`/`outcome`/`run_id`; `row_failed` used by `journal.day`. |
| `docs/superpowers/reviews/2026-12-07-honest-journal-rows.md` (new, T7) | Review Focus table, exact gate commands/counts, `unexecuted` list, carry-forward. |

---

### Task 1: One honest end-line facts contract

**Files:**
- Modify: `device/device/src/mcp.rs` (add the contract beside `run_id_of`/`end_line_verdict` near `:2387-2420`; replace the `(end_ok, end_error_kind)` extraction at `:1198` and the `audit_end` arguments at `:1204-1217`; harden the unparsable `runs.exec` arm of `end_line_verdict` at `:2405-2417`)
- Test: inline `#[cfg(test)]` tests in the same file (existing test module near `:2799-2823`)

**Interfaces:**
- Consumes: existing `end_line_verdict(tool: &str, text: &str) -> (bool, Option<&'static str>)` (`mcp.rs:2405`), `summarize_outcome(tool: &str, text: &str) -> Option<String>` (`:2419`), `run_id_of(tool: &str, text: &str) -> Option<String>` (`:2387`). No new crate.
- Produces: `#[derive(Debug, PartialEq, Eq)] pub(crate) struct EndLineFacts { pub ok: bool, pub error_kind: Option<&'static str>, pub outcome: Option<String>, pub run_id: Option<String> }` and `pub(crate) fn end_line_facts(tool: &str, text: &str) -> EndLineFacts`. Both later tasks consume this exact type. The audit `end` line must use `facts.ok` and `facts.error_kind`; `outcome`/`run_id` stay as today (from `summarize_outcome`/`run_id_of`, now obtained from the same function).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn an_unknown_run_answer_has_no_success_and_no_exit() {
    let f = end_line_facts("runs.exec", r#"{"id":"run-1","state":"unknown","replayed":true}"#);
    assert_eq!(f.ok, false);
    assert_eq!(f.error_kind, Some("unknown_result"));
    assert_eq!(f.outcome, None, "unknown invents no outcome");
    assert_eq!(f.run_id.as_deref(), Some("run-1"));
}

#[test]
fn a_failed_replay_answer_is_run_failed() {
    let f = end_line_facts("runs.exec", r#"{"id":"run-1","state":"failed"}"#);
    assert_eq!(f.error_kind, Some("run_failed"));
    assert_eq!(f.outcome, None, "a replay has no exit code to summarise");
}

#[test]
fn a_succeeded_replay_answer_keeps_exit_and_run_id() {
    let f = end_line_facts("runs.exec", r#"{"id":"run-1","state":"succeeded","exit_code":0}"#);
    assert_eq!(f.ok, true);
    assert_eq!(f.error_kind, None);
    assert_eq!(f.outcome.as_deref(), Some("exit 0"));
    assert_eq!(f.run_id.as_deref(), Some("run-1"));
}

#[test]
fn a_non_runs_tool_answer_has_no_outcome_or_run_id() {
    let f = end_line_facts("files.read", "Bearer srm_secret file body");
    assert_eq!(f.ok, true);
    assert_eq!(f.error_kind, None);
    assert_eq!(f.outcome, None, "no other tool's answer becomes an audit outcome");
    assert_eq!(f.run_id, None, "no other tool claims a run id");
}

#[test]
fn a_malformed_runs_exec_answer_is_unknown_not_success() {
    let f = end_line_facts("runs.exec", "not json");
    assert_eq!(f.ok, false, "an unreadable answer is not a confirmed success");
    assert_eq!(f.error_kind, Some("unknown_result"));
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 end_line_facts`
Expected: FAIL — `end_line_facts` and `EndLineFacts` do not exist.

- [ ] **Step 3: Implement `EndLineFacts` and wire the audit call site**

Define the struct and `end_line_facts`: call `end_line_verdict`, `summarize_outcome` and `run_id_of` once each. In `end_line_verdict`, change only the `runs.exec` unparsable/missing-state fallthrough from `(true, None)` to `(false, Some("unknown_result"))`; keep the existing `Some("unknown")`, `failed|timed_out|signalled|cancelled` and `runs.status` arms verbatim. At the `Ok(text)` dispatch arm, replace `let (end_ok, end_error_kind) = end_line_verdict(name, &text);` with `let facts = end_line_facts(name, &text);` and pass `facts.ok` / `facts.error_kind` to `audit_end`; keep `outcome.as_deref()` / `run_id.as_deref()` sourced from the same `facts` values. Keep `audit_end`'s signature unchanged.

- [ ] **Step 4: Run the tests to verify they pass**

Run: the Step 2 command, then:
`PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 an_unknown_end_line_is_not_success`
`PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 a_replay_end_line_is_neither_success_nor_executed_failure`
Expected: all five new tests and both existing end-line tests PASS; no change to the existing audit assertions.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/mcp.rs
git commit -m "feat(journal): give audit and journal one honest end-line verdict"
```

---

### Task 2: `call.finished` stops reporting `ok:true` for an unconfirmed run

**Files:**
- Modify: `device/device/src/mcp.rs:1219-1237` (the `call.finished` payload in the `Ok(text)` arm)
- Test: inline `#[cfg(test)]` tests in `mcp.rs`

**Interfaces:**
- Consumes: `end_line_facts` from Task 1; existing helpers `journaled_server` (`mcp.rs:8163`), `tools_call` (`:8475`), `read_window_of` (`:3667`), `json_of` (`:2816`), `Runs::with_live` and `LiveRuns::set_state`.
- Produces: a `call.finished` bus payload whose `ok` equals the audit `end` `ok` and which carries `error_kind` when the verdict names one. `outcome`/`run_id` are added in Task 3, not here.

- [ ] **Step 1: Write the failing tests**

```rust
#[cfg(unix)]
#[tokio::test]
async fn an_unknown_replay_journal_row_is_not_a_success() {
    // Same setup as `an_unknown_end_line_is_not_success` (mcp.rs:6852):
    // journaled_server, LiveRuns::new(), Runs::with_live, a wait:false keyed
    // runs.exec, live.set_state(&id, RunState::Unknown), then replay the same key.
    let document = read_window_of(&tools_call(&server, "journal.read", json!({ "limit": 20 })).await);
    let rows = document["rows"].as_array().expect("rows are an array");
    let replay_row = rows.iter()
        .find(|row| row["type"] == "call.finished" && row["tool"] == "runs.exec")
        .expect("the replay's outcome half is in the journal");
    assert_eq!(replay_row["ok"], false, "the journal cannot say the unconfirmed run worked");
    assert_eq!(replay_row["error_kind"], "unknown_result", "{replay_row}");
    for word in ["success", "succeeded", "completed", "done", "exit "] {
        assert!(!replay_row.to_string().to_ascii_lowercase().contains(word), "{replay_row}");
    }
}

#[tokio::test]
async fn the_audit_and_the_journal_agree_on_one_verdict() {
    // In the same server, a plain `host.facts` call audits ok:true and journals ok:true.
    let call = tools_call(&server, "host.facts", json!({})).await;
    assert_eq!(call["result"]["isError"], false);
    let row = /* newest call.finished for host.facts from journal.read */;
    assert_eq!(row["ok"], true);
    assert!(row.get("error_kind").is_none(), "no verdict name on a clean call");
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 unknown_replay_journal_row`
Expected: FAIL — `error_kind` is absent and `ok` is `true` on the replay row.

- [ ] **Step 3: Publish the verdict on `call.finished`**

In the `Ok(text)` arm's `payload` construction, set `"ok": facts.ok` (instead of the literal `true`) and insert `payload["error_kind"] = json!(facts.error_kind)` only when `facts.error_kind.is_some()`. Leave `tool`, `door`, `txn`, `row_kind`, `purpose` and the `txn.commit`/`txn.abort` receipt handling exactly as they are.

- [ ] **Step 4: Run the tests to verify they pass**

Run: the Step 2 command, then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 the_audit_and_the_journal_agree`
Expected: both PASS; `an_unknown_end_line_is_not_success` still PASS.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/mcp.rs
git commit -m "feat(journal): carry the end-line verdict on call.finished"
```

---

### Task 3: `call.finished` carries `outcome` and `run_id` only for `runs.exec`

**Files:**
- Modify: `device/device/src/mcp.rs:1219-1237` (same payload; single writer after Task 2)
- Test: inline `#[cfg(test)]` tests in `mcp.rs`

**Interfaces:**
- Consumes: `EndLineFacts` from Task 1; `RunState::{Succeeded, Failed, Unknown}` from `crate::runs_live` (`:38-49`); the `journaled_server` / `tools_call` / `read_window_of` helpers.
- Produces: `call.finished` rows with `outcome` and `run_id` present exactly when the verdict supplies them; both fields absent on every other tool's row.

- [ ] **Step 1: Write the failing tests**

```rust
#[cfg(unix)]
#[tokio::test]
async fn a_succeeded_replay_journal_row_names_one_run_and_exit() {
    // accept wait:false keyed run; live.set_state(&id, RunState::Succeeded(0)); replay;
    // read journal.read limit 20; find newest call.finished for runs.exec.
    assert_eq!(row["ok"], true);
    assert_eq!(row["outcome"], "exit 0");
    assert_eq!(row["run_id"], id);
    assert!(row.get("error_kind").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_replay_journal_row_says_run_failed_without_an_exit() {
    // live.set_state(&id, RunState::Failed(7)); replay; read journal.
    assert_eq!(row["ok"], false);
    assert_eq!(row["error_kind"], "run_failed");
    assert!(row.get("outcome").is_none(), "a replay has no observed exit code");
    assert_eq!(row["run_id"], id, "the row still names the one run it refers to");
    assert!(row.to_string().to_ascii_lowercase().matches("exit ").count() == 0);
}

#[tokio::test]
async fn a_files_read_journal_row_has_no_outcome_no_run_id() {
    // tools_call(&server, "files.read", ...) then journal.read.
    assert!(row.get("outcome").is_none());
    assert!(row.get("run_id").is_none());
    assert_eq!(row["ok"], true);
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 replay_journal_row`
Expected: FAIL — `outcome`/`run_id` absent on the succeeded/failed replay rows.

- [ ] **Step 3: Add the two derived fields**

After the Task 2 `error_kind` insertion, add `if let Some(outcome) = facts.outcome { payload["outcome"] = json!(outcome); }` and `if let Some(run_id) = facts.run_id { payload["run_id"] = json!(run_id); }`. No other field is added; do not copy the tool answer's text into the journal.

- [ ] **Step 4: Run the tests to verify they pass**

Run: the Step 2 command, then:
`PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 journal_read_summarises_a_call_without_its_payload`
Expected: all three new tests PASS and the no-payload-relay witness still PASS.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/mcp.rs
git commit -m "feat(journal): expose bounded outcome and run id on runs journal rows"
```

---

### Task 4: `journal.read` projects the new fields without relaying the payload

**Files:**
- Modify: `device/device/src/capabilities/journal.rs:393-426` (`machine_row`)
- Test: inline `#[cfg(test)]` tests in `mcp.rs` (the journal capability has no test module; its projection is exercised through the real MCP door)

**Interfaces:**
- Consumes: `summrise_bus::Envelope`; `machine_row(envelope: &summrise_bus::Envelope) -> Value` (private, `:393`); `journaled_server` and `bus.publish_traced` from the `journal_day_counts_the_day_by_door_and_failure` pattern (`mcp.rs:8186`).
- Produces: a `machine_row` allow-list that also projects `error_kind`, `outcome` and `run_id` from a `call.` payload, still bounded by `MAX_READ_ROWS` and still with no `payload` key.

- [ ] **Step 1: Write the failing test**

```rust
#[tokio::test]
async fn a_projected_journal_row_has_no_secret_and_no_payload() {
    // journaled_server; publish_traced("call.started", "t-1", {"tool":"runs.exec","door":"loopback"})
    // publish_traced("call.finished", "t-1", {
    //   "tool":"runs.exec","ok":false,"error_kind":"unknown_result",
    //   "outcome":"unknown","run_id":"run-1",
    //   "secret":"Bearer srm_secret from /tmp/leak.log"
    // })
    let document = read_window_of(&tools_call(&server, "journal.read", json!({ "limit": 20 })).await);
    let row = document["rows"].as_array().unwrap()
        .iter().find(|r| r["type"] == "call.finished").unwrap();
    assert_eq!(row["error_kind"], "unknown_result");
    assert_eq!(row["outcome"], "unknown");
    assert_eq!(row["run_id"], "run-1");
    assert!(row.get("payload").is_none());
    let text = row.to_string();
    assert!(!text.contains("Bearer srm_secret") && !text.contains("/tmp/leak.log"));
    assert!(row["payload_bytes"].as_u64().unwrap_or(0) > 0);
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 a_projected_journal_row_has_no_secret`
Expected: FAIL — `error_kind` is absent from the projected row.

- [ ] **Step 3: Extend the `machine_row` allow-list**

Inside the existing `if envelope.kind.starts_with("call.")` block, add three `if let Some(value) = payload.get("<field>").and_then(Value::as_str)` branches for `error_kind`, `outcome` and `run_id`, each assigning into `row` exactly as `tool`/`reason`/`door` do. Do not add a branch for any other key; do not serialise the payload itself.

- [ ] **Step 4: Run the test to verify it passes**

Run: the Step 2 command; then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 journal_` (all journal witnesses green).
Expected: new test PASS; `journal_read_summarises_a_call_without_its_payload` still PASS.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/journal.rs device/device/src/mcp.rs
git commit -m "feat(journal): project honest verdict fields without the payload"
```

---

### Task 5: `journal.day` counts unconfirmed and failed replays as failures

**Files:**
- Modify: `device/device/src/capabilities/journal.rs:277-301` (extract a named `row_failed` helper and use it at `:293`)
- Test: a new inline `#[cfg(test)] mod tests` in `capabilities/journal.rs`, plus an inline real-MCP test in `mcp.rs`

**Interfaces:**
- Consumes: `end_line_facts` (Task 1) for the setup; `day_of` (`mcp.rs:8173`), `journaled_server`, `LiveRuns::set_state`.
- Produces: `fn row_failed(payload: &Value) -> bool` with the body `payload.get("ok").and_then(Value::as_bool) != Some(true)`; `day_calls_document` calls `row_failed(&row.payload)` instead of the inline expression, so the `failed` count follows the one `ok` published in Task 2.

- [ ] **Step 1: Write the failing tests**

```rust
// in device/device/src/capabilities/journal.rs
#[cfg(test)]
mod tests {
    use super::row_failed;
    use serde_json::json;

    #[test]
    fn a_row_without_ok_counts_as_failed() {
        assert_eq!(row_failed(&json!({"ok": true})), false);
        assert_eq!(row_failed(&json!({"ok": false})), true);
        assert_eq!(row_failed(&json!({})), true, "a missing ok is not a success");
        assert_eq!(row_failed(&json!({"ok": "true"})), true, "a non-bool ok is not a success");
    }
}

// in device/device/src/mcp.rs
#[cfg(unix)]
#[tokio::test]
async fn journal_day_counts_an_unknown_replay_as_a_failure() {
    // journaled_server + LiveRuns; wait:false keyed runs.exec; set Unknown; replay;
    // let now = crate::http::now_ms() as u64;
    let document = day_of(&server, now - 3_600_000, now + 60_000).await;
    let loopback = &document["calls"]["loopback"];
    assert_eq!(loopback["calls"], 2, "the accept and the replay are both calls");
    assert_eq!(loopback["failed"], 1, "the unconfirmed replay is a failure, not a success");
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 row_failed`
Expected: compile FAIL — `row_failed` does not exist. Then run the `journal_day_counts_an_unknown_replay` filter: because Task 2 has already published `ok:false`, that assertion may already pass; record that honestly in the commit message and keep it as the drift pin — never weaken it.

- [ ] **Step 3: Name and reuse the rule**

Add `fn row_failed(payload: &Value) -> bool` in `capabilities/journal.rs` with the exact body above, and replace the inline `let failed = ...` in `day_calls_document` with `let failed = row_failed(&row.payload);`. No counting, door-resolution or lookback behavior changes.

- [ ] **Step 4: Run the tests to verify they pass**

Run: the Step 2 command, then:
`PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 journal_day_counts_the_day_by_door_and_failure`
Expected: both PASS with unchanged door buckets and `scanned`/`more` assertions.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/journal.rs device/device/src/mcp.rs
git commit -m "test(journal): pin failure accounting for an unconfirmed replay"
```

---

### Task 6: Denials carry `error_kind`, and no verdict leaks a secret

**Files:**
- Modify: `device/device/src/mcp.rs:1240-1279` and `:1285-1322` (the two `call.denied` payloads in the `execute_call` error arms)
- Modify: `device/device/src/capabilities/journal.rs:393-426` (already extended in Task 4; no new production change expected here)
- Test: inline `#[cfg(test)]` tests in `mcp.rs`

**Interfaces:**
- Consumes: existing `reason` field on `call.denied`; `machine_row`'s Task 4 projection.
- Produces: every `call.denied` row carries `error_kind` equal to its `reason`, with `ok:false`; `reason` is retained unchanged for compatibility.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test]
async fn a_denied_journal_row_carries_the_same_error_kind_without_a_leak() {
    // tools_call(&server, "tool.the.device.does.not.offer", {"v":"Bearer srm_secret"}).await;
    // read journal.read limit 20; find the newest call.denied row.
    assert_eq!(row["ok"], false);
    assert_eq!(row["error_kind"], row["reason"], "one field name for journal readers");
    assert_eq!(row["reason"], "unknown_tool");
    for secret in ["Bearer srm_secret", "tool.the.device.does.not.offer"] {
        assert!(!row.to_string().contains(secret), "no argument or secret on the row");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_journal_row_never_carries_a_command_an_arg_or_output() {
    // wait:false keyed runs.exec with command "printf", arg "Bearer srm_secret", env TOKEN;
    // set Unknown; replay; read journal.read; find the replay call.finished row.
    let text = row.to_string();
    for leak in ["Bearer srm_secret", "TOKEN", "printf", "stdout", "stderr", "/tmp/"] {
        assert!(!text.contains(leak), "journal rows carry verdicts, not payloads: {text}");
    }
    assert_eq!(row["ok"], false);
    assert_eq!(row["error_kind"], "unknown_result");
    assert!(row.get("payload").is_none());
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 denied_journal_row`
Expected: FAIL — `error_kind` absent on `call.denied` rows.

- [ ] **Step 3: Add `error_kind` to both denial payloads**

In each `call.denied` payload in `execute_call`, add `"error_kind": kind` (the same closed `&'static str` already used as `reason`) beside `"reason": kind`. Keep `ok:false`, `tool`, `door`, `txn` and `row_kind` unchanged; do not interpolate `message` or `data` into the payload.

- [ ] **Step 4: Run the tests to verify they pass**

Run: the Step 2 command, then `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 a_journal_row_never_carries_a_command`
Expected: both PASS; all prior `journal_*` and end-line tests still PASS.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/mcp.rs
git commit -m "test(journal): pin honest, leak-free denial and unknown rows"
```

---

### Task 7: Whole-branch gate and review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-07-honest-journal-rows.md`
- Test: the note itself plus the whole-branch gate commands below

**Interfaces:**
- Consumes: all six prior tasks; no new production symbol.
- Produces: a review note with the five Review Focus verdicts and named tests, exact commands/exit codes/counts, the `unexecuted` list, and carry-forward obligations.

- [ ] **Step 1: Write the failing check — the note does not exist**

Run: `test -f docs/superpowers/reviews/2026-12-07-honest-journal-rows.md`
Expected: FAIL.

- [ ] **Step 2: Run the whole-branch gate**

```bash
export PATH=/home/zss/.cargo/bin:$PATH
cd <worktree-root>
[ "$(ps -eo comm | grep -cE '^(cargo|rustc)$')" = 0 ]
cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2
cargo fmt --manifest-path device/Cargo.toml -p summrise-device -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets --offline -j 2 -- -D warnings
node scripts/check-activity-contract.mjs
node --test --test-concurrency=1 scripts/*.test.mjs
node scripts/check-architecture.mjs
npm --prefix device/console/web run typecheck
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser
git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock
```

Expected: every command exit 0; the last `git diff` empty; no evidence file contains a token, seed, command body, secret, host path or output preview. If `device/console/web/node_modules` is missing, symlink the main worktree's existing install (gitignored) before the Node/browser gates; no source or lockfile changes. Browser gate is a real headless Chrome on this build host, not device acceptance.

- [ ] **Step 3: Write the review note**

Record each gate's actual output/counts and exit codes, the five Review Focus verdicts with test names (`an_unknown_replay_journal_row_is_not_a_success`, `journal_day_counts_an_unknown_replay_as_a_failure`, `a_failed_replay_journal_row_says_run_failed_without_an_exit`, `a_files_read_journal_row_has_no_outcome_no_run_id`, `a_denied_journal_row_carries_the_same_error_kind_without_a_leak`), and an explicit `unexecuted` list: Windows-native builds/runs, installed-device acceptance, native helper, canary/Task 8, hosted/multi-user service, and every merge/push/deploy. State plainly that an honest journal row proves what the device asserted about a run — not that the command was correct or the output complete — and that the 512-row/64-entry eviction and detached-worker residuals from the Recoverable Runs closeout remain unchanged. Re-run the gate after any fix; never weaken an assertion.

- [ ] **Step 4: Verify the note**

Run: `test -f docs/superpowers/reviews/2026-12-07-honest-journal-rows.md && grep -c 'unexecuted' docs/superpowers/reviews/2026-12-07-honest-journal-rows.md`
Expected: exit 0 and a positive count.

- [ ] **Step 5: Commit**

```bash
git add docs/superpowers/reviews/2026-12-07-honest-journal-rows.md
git commit -m "docs(journal): record honest journal rows gate and honest limits"
```

---

## Task Ordering and Dependencies

| Lane | Tasks | Rule |
|---|---|---|
| `mcp.rs` (single writer) | T1 → T2 → T3 → T6 | Every task in this lane edits the same file; strictly one writer in this order. T2/T3 cannot start until Task 1's `end_line_facts` type is fixed; T6 reuses the Task 4 projection. |
| `capabilities/journal.rs` (single writer) | T4 → T5 → T6 | T5 depends on T2's `ok` (payload) and T4's `row_failed` placement; T6 depends on T4's projection. |
| Gate | T7 after all | One writer for the review note; no production edit. |

Parallel start: **T1 is the exact first task** and has no parallel companion (both later lanes consume its type). The two file lanes are independent once T1 lands: T2/T3 in `mcp.rs` and T4 in `capabilities/journal.rs` can be prepared in parallel only if the `mcp.rs` writer commits before any `mcp.rs` test in T4 is added; T4's own production edit is in a different file, so a reviewer can reject T4's projection without affecting T2/T3. Each commit is independently reviewable: a reviewer can reject the `journal.day` counting rule without reopening the verdict contract, and vice versa. No task performs merge, push, deploy or device acceptance.

## Known Risks

1. **Dual-verdict drift** — the highest risk: if a future task writes `ok`/`error_kind` on the journal row from a second code path, the journal and audit can disagree again. Mitigation: `end_line_facts` is the only producer, pinned by T1's pure tests plus T2's `the_audit_and_the_journal_agree_on_one_verdict`; T7 lints whole targets and re-runs all journal/end-line witnesses.
2. **Payload leak through the wider projection** — adding three projected fields to `machine_row` could be copied into a generic "relay everything" change and expose a command, argument or output body. Mitigation: Task 4 adds only three `as_str` allow-list branches and T4/T6 assert no `payload` key, no `Bearer srm_secret`, no `TOKEN`, no `/tmp/` path and `payload_bytes > 0`; `outcome` is capped by `OUTCOME_SUMMARY_MAX` and only `runs.exec` supplies one.
3. **Collision with the in-flight Restart-safe Runs branch** — that plan also edits `capabilities/runs.rs` tests that drive `LiveRuns` state; a rebase could touch the same setup code. Mitigation: no shared file is edited here (`mcp.rs` + `capabilities/journal.rs` only); the plan's base is the APPROVED `a7b383e1`, tests reuse the existing `Runs::with_live` seam and `mcp.rs` helpers, and the Restart-safe plan explicitly declines to change `mcp.rs` end-line logic (`2026-12-06-next-workstream.md:331`). If it lands first, rebase and keep the seam; do not change the replay wire shape.

Additional scope risks: (a) the `unknown`→`failed` label in the console Activity adapter is a separate product question and is deliberately **not** changed here — this workstream only guarantees the journal never says `ok:true` for an unknown run; (b) the malformed-`runs.exec` hardening in Task 1 is defensive (the built-in capability always emits JSON) and is pinned by a unit test, never used to invent a state; (c) Windows-native identity/device behavior, installed-device proof and hosted rollout remain `unexecuted` / operator-gated and must never be reported green; (d) an honest row proves *what the device asserted*, not command correctness or output completeness.
