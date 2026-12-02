# Restart-Safe Runs — Durable Executor Idempotency and Honest Recovery Implementation Plan

> **STATUS (closeout — docs-only update):** **CODE-COMPLETE** on `feat/restart-safe-runs` at **true
> final HEAD `b17939b1`** (base `a7b383e1`; plan also references main `8a6092cf`; nine commits T1
> `afe4340f` … T8 note `b17939b1`). Final whole-branch review **APPROVED** — 0 Critical / 0 High /
> 0 Medium / 0 Low, 1 Informational wording nit carried (`.superpowers/sdd/final-review-restart.md`).
> Gate **GATE-COMPLETE-NOT-ALL-GREEN**: final `check.sh` exit 0 (53 × `test result: ok`, 0 `FAILED`;
> bin 1113/0/2; `runs_restart` 4/4; fmt/clippy 0; activity contract 11 fixtures/14 verbs; manifest/lock
> diff empty), but the prescribed `node --test --test-concurrency=1 scripts/*.test.mjs` failed twice
> (243/11 then 242/12) and is recorded **NOT green** against the prior 254/0 baseline — ruled
> ACCEPTABLE WITH DISCLOSURE per console T9 (`.superpowers/sdd/final-review-console-runs.md:74,78`);
> **no full-block all-green `node --test` exists**. Branch is **unpushed / unmerged**; **DO NOT merge,
> push, deploy, touch a device or perform canary/Task 8 steps** in this workstream. Committed note:
> `docs/superpowers/reviews/2026-12-06-restart-safe-runs.md` (on the unpushed branch, in the feature
> worktree); closeout: `.superpowers/sdd/RESTART-SAFE-CLOSURE.md`.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make a lost-response retry after a device restart name the original run instead of spawning a second process, and keep the recovery answer honest — the replay carries only the executor's original id and `unknown`, never an invented exit code, output or success.

**Architecture:** Add a small, append-only, digest-only idempotency ledger beside the existing durable `runs.jsonl` history. `LiveRuns`, today boot-scoped and in-memory, loads this ledger at construction so a key accepted before a restart still replays; it refuses before spawn when the ledger cannot be written. The canonical request is compared by a domain-separated SHA-256 digest, so no key, command, argument, environment value or output body is persisted. `Runs::new` / `with_limits` use the durable store; `runs.exec`, `runs.get` and `runs.status` keep their wire shapes. No new MCP tool, no durable-history change, no console/panel/UI change, no new dependency.

**Tech Stack:** Rust 2021 (`summrise-device` only; `serde`, `serde_json`, existing `sha2 = "0.10"`, `summrise_mesh::keys::hex_encode`, `std::fs`), Node gate scripts for contract parity; no `Cargo.toml` / `Cargo.lock` change.

**Spec:**
- `.superpowers/sdd/final-review-runs.md:69-70,125` — APPROVED with the carry-forward limitation **"Boot-scoped 64-entry dedupe / restart → a lost-response retry after restart CAN spawn again"**, and the explicit obligation that this and the detached-worker case "must be carried into any hosted rollout and client-facing text before new-user paths open." This is the top unresolved, review-named reliability boundary; it is code work here, not an operator action.
- `docs/superpowers/plans/2026-11-23-user-first-product-roadmap.md:73-84` — Task 4 (M2), `:77` "幂等键须由执行端确认…丢响应后查询同一任务", `:80` "请求已接受但响应丢失…不会重复启动", `:112` M2 standard "丢响应不重复执行". The boot-scoped store satisfies the within-boot half only.
- `docs/superpowers/specs/2026-11-23-user-first-product-direction.md:79-83,112` — "网络超时必须区分'确定未发送'和'结果未知'…丢响应后查询同一任务；幂等键与执行状态要由设备确认".
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:19,45-52,58-66` — priority 2 "结果未知、断线恢复、审计连续性、数据完整性"; hard constraints "不把未知结果显示为成功、空结果或已停止" and "不自动重试结果未知的副作用".
- `docs/PRODUCT.md:31-44,61-65` — *Session* ("it said it ran it" with no evidence) and pillar 3 "record and brake": the run id and its honest state are the evidence.
- Current code gap (verified by reads in `.superpowers/worktrees/recoverable-runs`, not re-derived): `device/device/src/runs_live.rs:1-8,20,127-129` is explicitly boot-scoped with "no file I/O"; `accept` at `:180-213` compares the full canonical request in `Mutex<VecDeque<LiveRun>>` only; `Runs::with_limits` at `capabilities/runs.rs:464-471` calls `LiveRuns::new()`; `Runs::exec`'s replay arm at `:511` uses `.expect("a replayed run is live")`, which a restart replay would panic; `accept` at `:555-586` dedupes before spawn; `call` maps typed refusals at `:3529-3548`. The durable row shape at `:227-257,854-871` and the reader at `:809-825,1099-1149` are the pattern to mirror without changing them. `sha2 = "0.10"` is already in `device/device/Cargo.toml:64`.

## Workstream choice and evidence

**Picked: restart-durable idempotency for `runs.exec` with honest replay (the first carry-forward obligation in the Recoverable Runs final review)** — the highest-value item that is a named, open reliability defect, is not operator-gated, and is fully verifiable on this Linux host with Rust unit and real-binary integration tests plus the existing Node contract gate.

- **Why this beats the alternatives.** Kiln V1/V1.1, Panel Stage 3/4, Helper H1, console local trust and Recoverable Runs are code-complete/APPROVED with their residuals either explicitly ruled or routed to operator-only canary/Task 8, hosted deploy, Cloudflare Access or Windows-native acceptance (`KILN-V11-CLOSURE.md:52-85`, `PANEL-STAGE3-CLOSURE.md:57-68`, `PANEL-STAGE4-CLOSURE.md:54-74`, `HELPER-H1-CLOSURE.md:34-58`, `CONSOLE-TRUST-CLOSURE.md:68-89`, `final-review-runs.md:63-79`). Verifiable Receipts is **in flight** (T1–T7 committed; T6/T7 reviews, T8 gate and final review remain) and must not be displaced. Panel Stage 4's only Minor is a documentation omission in an already-ruled non-blocking Low (`final-review-panel-s4.md:67,72`). Hosted multi-tenant isolation is out of scope (`PRODUCT.md:25-27`), and merge/push/deploy/canary are OPERATOR-GATED (`2026-12-02-integration-readiness.md:7-9,168`).
- **Real defect, not taste.** Today a device restart discards all 64 boot-scoped dedupe entries (`runs_live.rs:1-8`). A client that lost the response to a keyed `runs.exec`, then reconnects after a reboot or update, is told the key is new and a **second process with side effects** is spawned. That is exactly the "unknown result silently retried" failure the roadmap's M2 completion standard forbids — and the review names it as a must-carry obligation, not a hypothetical.
- **Genuinely open and narrow.** No `runs-dedupe`, `DedupeRow` or key digest symbol exists anywhere in `device/device/src` (verified by grep). The change is confined to `runs_live.rs`, one new `runs_dedupe.rs`, and the existing `Runs` seams; no tool, schema, audit vocabulary, UI or durable-history shape changes.
- **Honest by construction.** The replay answer is `{id, state: "unknown", replayed: true}` with no exit code and no output. The original id is the recovery handle: `runs.get <id>` reads the final durable row if the run finished, and says `no run has that id` if it did not. A pre-restart id never gets a live `runs.status` page. Only domain-separated digests reach disk, so the ledger adds no key/command/env secret surface.
- **Independent of in-flight work.** The file list intersects the Receipts branch's plan (`2026-12-05-next-workstream.md:59-68`) in zero files: Receipts adds `device/device/Cargo.toml` `[[bin]]` entries, `src/bin/*`, `scripts/verify-receipt*` and reads `runs.jsonl` read-only; this plan touches `runs_live.rs`, `runs_dedupe.rs`, `capabilities/runs.rs` and adds an integration test. No `Cargo.toml`/`Cargo.lock` edit here, so no lock overlap.

## Dependency and execution precondition

Written against **`feat/recoverable-runs` TRUE FINAL HEAD `a7b383e1678229bd0dec76896994e66974d796d8`** (code/gate head `ae8934e3`; production code identical). Create a fresh worktree `.superpowers/worktrees/restart-safe-runs`, branch `feat/restart-safe-runs`, with `superpowers:using-git-worktrees` before Task 1. Do not touch `.superpowers/worktrees/verifiable-receipts`, `recoverable-runs`, `panel-stage4`, `panel-stage3`, `console-trust`, any `helper-*`/`kiln-*`, or the dirty main worktree. If the operator later integrates the approved branches into `main`, rebase; the only expected text overlap is in `device/device/src/capabilities/runs.rs` and `device/device/src/main.rs`, with no semantic conflict expected. **Do not merge, push, deploy, touch a device, or perform canary/Task 8 steps in this workstream.**

Shared host discipline: before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; `export PATH=/home/zss/.cargo/bin:$PATH`; `--offline -j 2`; never `--release`; run cargo with `--manifest-path device/Cargo.toml` from the worktree root; run Node with `--test-concurrency=1`. No command output, file content, token, key, seed or id becomes an evidence file. Every Windows-native/device-native/hosted case is recorded `unexecuted`, never green. Write scopes are single-owner per commit: `runs_dedupe.rs` + `main.rs` T1 then T2; `runs_live.rs` T3; `capabilities/runs.rs` T4→T5→T6 (one writer, in order); `tests/runs_restart.rs` T7; review note T8.

## Global Constraints

- Existing bounds are unchanged: `LIVE_MAX_RUNS = 64`, `LIVE_MAX_OUTPUT_BYTES = 64 * 1024`, `LIVE_MAX_KEY_BYTES = 128`, `LIVE_MAX_STATUS_PAGE = 64 * 1024` (`runs_live.rs:20-31`). New bounds: `DEDUPE_V = 1`, `DEDUPE_MAX_ROWS = 512`, `DEDUPE_READ_MAX_BYTES = 8 * 1024 * 1024`.
- The ledger is `<data>/runs-dedupe.jsonl`, append-only one JSON line per keyed accept, rotated to `<data>/runs-dedupe.1.jsonl` at 512 rows; reader skips empty, malformed and torn-tail lines exactly like `runs.rs:1099-1149`. A row carries only `{v, key_sha256, request_sha256, id, accepted_at_ms}`. No raw key, command, argument, env value, output byte or host path is ever persisted.
- Both digests are lowercase 64-hex SHA-256 with domain lines `summrise-run-dedupe-key-v1\n` and `summrise-run-dedupe-request-v1\n`; `request_sha256` is computed over the same canonical request tuple already built at `runs.rs:555-563` (command, args, cwd, timeout_ms, env, shell; key and `wait` absent). A digest collision is the only way to get a false replay or false conflict; the live in-memory comparison stays full-string (`runs_live.rs:189-195`) and is unchanged.
- Fail closed: if the ledger cannot be loaded or appended, `runs.exec` refuses before spawn with `ToolError::Declined { kind: "dedupe_unavailable" }`. No child, no live reservation, no durable row, no minted key. A spawn failure removes both the live reservation and the ledger row so a corrected request can reuse the key (`runs.rs:606-618`).
- Replay after restart is `{id, state: "unknown", replayed: true}` — no `exit_code`, no `stdout`/`stderr`, no fabricated duration, never `succeeded`/empty/stopped. `runs.get <id>` is the documented recovery path. `runs.status` remains read-only and boot-scoped: a pre-restart id is `no_such_run` with no output bytes, never an empty success.
- After 512 distinct keyed accepts the oldest ledger row is evicted by rotation; that evicted key can spawn again on retry. This is the new, smaller, documented residual — not an accidental behavior.
- No new dependency, no `Cargo.toml`/`Cargo.lock` change, no schema version bump, no new MCP tool, no change to `runs.jsonl` rows, the 57-tool catalogue, 14-verb parity, panel/console/UI files, push, merge, deploy or device step.

## Review Focus

The five inputs the spec implies that the current within-boot happy path never exercises. Each is pinned by a named test in the owning task.

- A keyed run's response is lost and the device restarts → same key and request replays the original id with `state: "unknown"`, one process only → T3 `a_durable_key_replays_after_a_simulated_restart`, T5 `a_lost_response_retry_after_restart_does_not_spawn_twice`, T5 `a_replay_after_restart_is_state_unknown_with_no_output_or_exit_code`.
- A retry reuses the key after restart but changes the request, or a spawn failed and the key was released → conflict, not a second spawn / not a wedged key → T3 `a_durable_key_with_a_different_request_is_a_conflict_after_restart`, T4 `a_key_reused_after_spawn_failure_is_usable_again`.
- The ledger is absent, unwritable or malformed (torn tail, unknown `v`) → typed refusal before spawn, no live run, no invented replay; malformed lines are skipped like the device's own history reader → T1 `a_v2_row_is_refused_not_defaulted`, T2 `a_torn_tail_and_malformed_lines_are_skipped`, T3 `an_unwritable_dedupe_log_refuses_before_any_reservation`, T4 `a_dedupe_store_failure_declines_before_spawn`.
- The key or request contains a credential-shaped env value or a newline → only domain-separated digests reach disk; no raw key, command, env value or output body appears in the ledger or a verdict → T1 `a_request_digest_never_contains_an_env_value`, T7 `the_ledger_contains_only_digests`, T7 `no_key_or_env_value_is_written_to_disk`.
- A client queries `runs.status` with a pre-restart id or retries a key past the eviction cap → `no_such_run` / honest replay boundary, never an empty success or silently-spawned second run → T6 `a_status_for_a_pre_restart_run_is_no_such_run_not_empty_success`, T7 `an_evicted_key_is_no_longer_replayed`, T5 `an_unknown_replay_end_line_is_not_success`.

---

## File Structure

| File | Responsibility |
|---|---|
| `device/device/src/runs_dedupe.rs` (new) | Pure row/digest/codec plus the bounded private file-backed `DedupeLog`. No history read, no tool surface. |
| `device/device/src/main.rs:44` (one line) | `mod runs_dedupe;` beside `mod runs_live;`. |
| `device/device/src/runs_live.rs` (modify) | `LiveRuns::load(data)`; consult/record/forget the durable log in `accept`/`remove`; `AcceptOutcome::StoreUnavailable`. |
| `device/device/src/capabilities/runs.rs` (modify) | Production constructors use the durable store; `RunsError::DedupeUnavailable` + typed refusal; panic-free replay result; tests. |
| `device/device/tests/runs_restart.rs` (new) | Real-process MCP wire proof of one spawn across a killed-and-restarted device, plus digest-only at-rest bytes. |
| `docs/superpowers/reviews/2026-12-06-restart-safe-runs.md` (new, T8) | Review Focus table, gate evidence, `unexecuted` list, carry-forward obligations. |

---

### Task 1: Dedupe row, domain-separated digests and bounded codec

**Files:**
- Create: `device/device/src/runs_dedupe.rs`
- Modify: `device/device/src/main.rs:44` (add `mod runs_dedupe;` immediately above `mod runs_live;`)
- Test: inline `#[cfg(test)] mod tests` in `runs_dedupe.rs`

**Interfaces:**
- Consumes: `sha2::{Sha256, Digest}` and `summrise_mesh::keys::hex_encode` (both already dependencies); no new crate.
- Produces: `DEDUPE_V: u8 = 1`; `pub(crate) struct DedupeRow { pub v: u8, pub key_sha256: String, pub request_sha256: String, pub id: String, pub accepted_at_ms: u64 }` with `#[serde(deny_unknown_fields)]`; `pub(crate) enum DedupeError { Malformed, UnsupportedVersion, TooLarge }` with `Display`; `pub(crate) fn key_digest(key: &str) -> String`; `pub(crate) fn request_digest(canonical_request: &str) -> String`; `pub(crate) fn validate_row(row: &DedupeRow) -> Result<(), DedupeError>`; `pub(crate) fn encode_row(row: &DedupeRow) -> String`; `pub(crate) fn decode_line(line: &str) -> Result<DedupeRow, DedupeError>`. Each digest is lowercase 64-hex SHA-256 of its domain line concatenated with the UTF-8 input bytes. `validate_row` requires `v == 1` (else `UnsupportedVersion`), both digests exactly 64 lowercase hex, `id` 1..=128 visible ASCII with no control characters, and `accepted_at_ms` any `u64`; `decode_line` trims only the trailing `\n`/`\r\n`, parses serde_json with `deny_unknown_fields`, then validates. No file or clock call in this module yet.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_key_digest_is_domain_separated_and_lowercase_hex() {
    let d = key_digest("key-1");
    assert_eq!(d.len(), 64);
    assert!(d.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
    assert_ne!(d, request_digest("key-1"));
    assert_ne!(d, key_digest("key-2"));
}
#[test]
fn a_request_digest_never_contains_an_env_value() {
    let canonical = r#"["echo","srm_secret_value",null,null,{"TOKEN":"srm_secret_value"},false]"#;
    let d = request_digest(canonical);
    assert!(!d.contains("srm_secret_value"));
    assert!(!d.contains("TOKEN"));
}
#[test]
fn a_v2_row_is_refused_not_defaulted() {
    let line = r#"{"v":2,"key_sha256":"<64hex>","request_sha256":"<64hex>","id":"run-1","accepted_at_ms":1}"#;
    assert!(matches!(decode_line(line), Err(DedupeError::UnsupportedVersion)));
}
#[test]
fn a_malformed_digest_is_refused() {
    let mut row = valid_row(); row.key_sha256 = "ABC".into();
    assert!(matches!(validate_row(&row), Err(DedupeError::Malformed)));
}
#[test]
fn a_torn_line_is_a_typed_refusal() {
    assert!(matches!(decode_line("{\"v\":1,\"key_sha"), Err(DedupeError::Malformed)));
}
```

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_dedupe`
Expected: compile FAIL — module absent.

- [ ] **Step 3: Implement the pure contract**

Use `hex_encode(&Sha256::digest(...))`; encode with `serde_json::to_string`, decode with `serde_json::from_str::<DedupeRow>`; keep all validation in `validate_row`, called by both `decode_line` and `encode_row`. `#![allow(dead_code)]` is permitted until T3 consumes the module; remove it in T3 if clippy reports no remaining dead items.

- [ ] **Step 4: Run tests to verify GREEN**

Run: same command as Step 2.
Expected: five tests PASS; `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` remains green.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/runs_dedupe.rs device/device/src/main.rs
git commit -m "feat(runs): add digest-only dedupe records and a bounded codec"
```

### Task 2: Bounded private file-backed dedupe log

**Files:**
- Modify: `device/device/src/runs_dedupe.rs`
- Test: inline tests in the same file

**Interfaces:**
- Consumes: Task 1's `DedupeRow`, `DedupeError`, `decode_line`, `encode_row`, `validate_row`; `crate::fsutil::create_new_sibling_private` (`device/device/src/fsutil.rs:31`); `std::fs`.
- Produces: `pub(crate) const DEDUPE_FILE: &str = "runs-dedupe.jsonl"`, `DEDUPE_ROTATED_FILE: &str = "runs-dedupe.1.jsonl"`, `DEDUPE_MAX_ROWS: usize = 512`, `DEDUPE_READ_MAX_BYTES: u64 = 8 * 1024 * 1024`; `pub(crate) struct DedupeLog { rows: VecDeque<DedupeRow> }` with `load(data: &Path) -> Result<Self, io::Error>`, `find(&self, key: &str) -> Option<&DedupeRow>`, `push(&mut self, row: &DedupeRow) -> Result<(), io::Error>`, `forget(&mut self, key: &str) -> bool`, `len(&self) -> usize`. `load` reads current then rotated file, newest-first, with an 8 MiB cap per file and the same skip-malformed/torn-tail rule as `runs.rs:1099-1149`, keeping at most 512 rows. `push` appends one line and flushes under a private (Unix 0600) create; when the current file reaches 512 rows, rotate by `fs::rename` to `runs-dedupe.1.jsonl` before appending (mirror `runs.rs:1184`). `forget` removes the matching key from memory and rewrites the current file atomically through a private temp sibling; a missing key is a `false` no-op.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_log_survives_a_new_instance() { /* push row; DedupeLog::load(dir) finds same key/id */ }
#[test]
fn a_torn_tail_and_malformed_lines_are_skipped() {
    /* write "garbage\n{\"v\":1,...}\n{\"v\":1,\"key_sha" -> load finds exactly one row */
}
#[test]
fn the_log_rotates_at_the_row_cap_and_keeps_the_newest() {
    /* push DEDUPE_MAX_ROWS+1 rows; load().len()==512; find(newest) is Some, find(oldest) is None */
}
#[test]
fn no_raw_key_or_env_value_reaches_the_file() {
    /* push a row built from key_digest("srm_secret")/request_digest(...); read file text;
       assert!(!text.contains("srm_secret")); assert digest lines are lowercase 64-hex */
}
#[cfg(unix)]
#[test]
fn the_log_file_is_private_on_unix() { /* push; metadata().permissions().mode() & 0o077 == 0 */ }
```

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_dedupe`
Expected: FAIL — `DedupeLog` absent.

- [ ] **Step 3: Implement the log**

Mirror the device's own history reader/writer patterns; on Windows record `unexecuted` for DACL enforcement rather than inventing a check. No run output, raw key or request body is written; only the five row fields. `load` on an absent file yields an empty log, never an error.

- [ ] **Step 4: Run tests to verify GREEN**

Run: same command as Step 2.
Expected: five tests PASS; existing `runs_live` and `capabilities::runs` tests still green.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/runs_dedupe.rs
git commit -m "feat(runs): add a bounded private idempotency ledger"
```

### Task 3: Durable-aware `LiveRuns::accept` and `remove`

**Files:**
- Modify: `device/device/src/runs_live.rs`
- Test: inline tests in the same file

**Interfaces:**
- Consumes: `DedupeLog`, `DedupeRow`, `key_digest`, `request_digest`, `DEDUPE_MAX_ROWS` (Task 2).
- Produces: `pub(crate) fn LiveRuns::load(data: &Path) -> Self` (a fresh store over `DedupeLog::load(data)`; a load failure is remembered as a broken log, never silently ignored); `LiveRuns::new()` unchanged (in-memory only, for tests); `AcceptOutcome::StoreUnavailable` (data-free). `accept` keeps the live-first exact-string lookup; when no live entry matches and a key is present, it looks up `key_digest(key)` in the log: identical `request_digest(canonical_request)` → `Replay(row.id)` with no live entry created; different digest → `Conflict`; absent → `push` a new row (`v = 1`, both digests, `id`, `accepted_at_ms = now_ms()`) and only then return `New`. A broken/unwritable log returns `StoreUnavailable` before any live mutation. `remove(id)` also calls `log.forget(key_digest_of_that_id)` so a failed spawn releases the key in both layers.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_durable_key_replays_after_a_simulated_restart() {
    let dir = temp_data();
    let first = LiveRuns::load(&dir);
    assert!(matches!(first.accept("run-1", Some("k"), "cmd --flag"), AcceptOutcome::New(_)));
    let restarted = LiveRuns::load(&dir);            // a new instance models a device restart
    assert!(matches!(restarted.accept("run-2", Some("k"), "cmd --flag"),
                     AcceptOutcome::Replay(ref id) if id == "run-1"));
    assert!(restarted.page("run-2", 0).is_none(), "no second run was reserved");
}
#[test]
fn a_durable_key_with_a_different_request_is_a_conflict_after_restart() { /* same key, other request */ }
#[test]
fn a_failed_spawn_releases_the_durable_key() {
    /* accept then remove; a third LiveRuns::load accepts the same key as New */
}
#[test]
fn an_unwritable_dedupe_log_refuses_before_any_reservation() {
    /* data path is a regular file, not a dir; assert StoreUnavailable and page(id).is_none() */
}
```

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_live`
Expected: FAIL — `load`/`StoreUnavailable` absent.

- [ ] **Step 3: Implement**

Keep the method signatures and caps from Task 1 unchanged; put the log inside `LiveRuns` behind the same `Mutex` so accept/remove are one critical section. No `OnceLock`, no global, no path or key in any `Debug`/error sentence.

- [ ] **Step 4: Run tests to verify GREEN**

Run: same command as Step 2; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` (the existing boot-scoped tests use `LiveRuns::new()` and must not change).

- [ ] **Step 5: Commit**

```bash
git add device/device/src/runs_live.rs
git commit -m "feat(runs): make executor dedupe survive a device restart"
```

### Task 4: Wire production constructors and a panic-free honest replay result

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:340-405` (`RunsError` + `Display`), `:459-489` (`new`/`with_limits`/`with_live`), `:497-527` (`exec` replay arm), `:568-586` (`accept` outcome match), `:3529-3548` (`call` refusal mapping)
- Test: inline tests near `a_replayed_key_returns_the_same_id_without_a_second_spawn` (`:2531`)

**Interfaces:**
- Consumes: `LiveRuns::load`, `AcceptOutcome::StoreUnavailable` (Task 3); Task 2's `DedupeError`.
- Produces: `Runs::with_limits` constructs `LiveRuns::load(data)` instead of `LiveRuns::new()`; `Runs::with_live` keeps its caller-supplied store for tests; `RunsError::DedupeUnavailable` (Display: "the run idempotency ledger is unavailable; the command was not started"), mapped in `call` to `ToolError::Declined { kind: "dedupe_unavailable", data: None }`. `Runs::exec`'s replay arm replaces `.expect("a replayed run is live")` with an `unwrap_or` honest fallback: empty output, `truncated: false`, `exit_code: None` for `Unknown`, and never a success claim for a durable-only replay. `accept` maps `StoreUnavailable` to the new error before spawn. No existing error kind, tool schema or durable row changes; all other arms byte-identical.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_replay_after_a_restart_keeps_the_original_id_and_no_exit_code() {
    /* first Runs::new(dir) execs a keyed command to completion; second Runs::new(dir) execs the
       same key+request; assert original id, exit_code None, output empty, no "succeeded" */
}
#[test]
fn a_dedupe_store_failure_declines_before_spawn() {
    /* data dir is a regular file; assert Err(RunsError::DedupeUnavailable) and no counter line */
}
#[test]
fn a_key_reused_after_spawn_failure_is_usable_again() { /* spawn error, then corrected keyed exec succeeds */ }
```

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 restart_replay`
Expected: FAIL — `DedupeUnavailable` / durable `new` absent.

- [ ] **Step 3: Implement**

Change only the listed seams. Keep `Runs::get`, `Runs::status`, `append`, `finish`, process-group kill and the 57-tool catalogue untouched. `http.rs:1625` (`panel_run`) constructs a `Runs` for a read-only `get`; it now loads the bounded ledger too — acceptable because `DedupeLog::load` is capped at 8 MiB per file, and `http.rs` itself is not edited. No task writes `capabilities/runs.rs` in parallel with this one.

- [ ] **Step 4: Run tests to verify GREEN**

Run: same command as Step 2; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` and `node scripts/check-activity-contract.mjs`.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/runs.rs
git commit -m "feat(runs): wire durable dedupe into production and refuse on ledger failure"
```

### Task 5: Real MCP wire proof — one spawn across a restart

**Files:**
- Modify: `device/device/src/capabilities/runs.rs` (tests near `:2531` and the `call` tests near `:4364`)
- Test: inline tests in that file

**Interfaces:**
- Consumes: Task 4's wired `Runs::new`, `exec_with_key` outcome mapping at `:3574-3579`, `mcp.rs` end-line guard at `:2405-2417`.
- Produces: no new production symbol; a reviewable wire-level proof that the exact `runs.exec` answer for a restart replay is `{"id":"<original>","state":"unknown","replayed":true}` and that the audit end line is `unknown_result`, never success.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_lost_response_retry_after_restart_does_not_spawn_twice() {
    /* two Runs::new(dir) registries on the same <data>; command appends one line via printf;
       first keyed exec returns id; drop registry; second keyed exec on new registry;
       assert counter file has exactly one line and both ids are equal */
}
#[test]
fn a_replay_after_restart_is_state_unknown_with_no_output_or_exit_code() {
    /* assert the exact JSON object above: no exit_code, no stdout, no duration, no succeeded */
}
#[test]
fn a_finished_run_is_readable_by_its_replayed_id_after_restart() {
    /* after the replay, runs.get(id) returns the durable Record with its real exit status */
}
#[test]
fn an_unknown_replay_end_line_is_not_success() {
    /* drive the replay through the audit seam; assert error_kind == "unknown_result" */
}
```

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_restart`
Expected: FAIL — tests absent.

- [ ] **Step 3: Add the tests and any data-free wording they expose**

If a test shows a success word or a fabricated field in the replay answer, fix that seam in this task only. Do not add a field to the wire shape; do not change `mcp.rs` end-line logic beyond what the assertion requires.

- [ ] **Step 4: Run tests to verify GREEN**

Run: same command as Step 2; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` and `node scripts/check-activity-contract.mjs`.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/runs.rs
git commit -m "test(runs): pin one-spawn restart replay on the real MCP wire"
```

### Task 6: Honest `runs.status` for a pre-restart id

**Files:**
- Modify: `device/device/src/capabilities/runs.rs:3593-3625` (`runs.status` arm), tests near `:3314`
- Test: inline tests in that file

**Interfaces:**
- Consumes: `Runs::status` (`:849-851`) and the unchanged `no_such_run` mapping (`:3602`).
- Produces: no new production symbol beyond a documented refusal sentence if needed. `runs.status` for an id that exists only in the durable ledger or history returns `ToolError::Declined { kind: "no_such_run" }` with no output bytes and no exit code; it never invents a live page. `runs.get <id>` remains the documented path to a finished run's final row.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_status_for_a_pre_restart_run_is_no_such_run_not_empty_success() {
    /* write a keyed run, rebuild Runs::new(dir), call status(id): declined, no output, no success */
}
#[test]
fn a_replayed_id_never_renders_succeeded_without_a_durable_row() {
    /* key accepted with wait:false, restart before reap, status(id) refused and replay state unknown */
}
#[test]
fn a_restart_never_invents_a_live_cursor_page() { /* status(id, cursor) has no page and no next_cursor */ }
```

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_status_after_restart`
Expected: FAIL — tests absent or a live page is returned.

- [ ] **Step 3: Implement the smallest honest refusal**

Keep the status arm read-only and its nine-field success shape unchanged; do not add a `history_recorded` fallback page. If a pre-restart id currently reaches a fabricated success, tighten the guard only.

- [ ] **Step 4: Run tests to verify GREEN**

Run: same command as Step 2; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_status` and `node scripts/check-activity-contract.mjs`.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/runs.rs
git commit -m "test(runs): keep post-restart status honestly unknown"
```

### Task 7: Real-binary integration gate — one spawn, digest-only at rest, bound pinned

**Files:**
- Create: `device/device/tests/runs_restart.rs`
- Test: that file (`#![cfg(unix)]`; drive `env!("CARGO_BIN_EXE_summrise-device")` exactly as `device/device/tests/mcp_client.rs:1-140` does — temp install + data dirs, install token from 32 fixture bytes, free loopback port, `/api/health` poll, `rmcp` streamable-HTTP client with the token as bearer)

**Interfaces:**
- Consumes: only the public MCP wire (`runs.exec`, `runs.get`, `files.read`) and filesystem bytes under the temp data dir. **`summrise-device` has no `lib.rs`, so this test must not `use` crate-internal types or `pub(crate)` constants; use the literal filenames `runs-dedupe.jsonl` / `runs-dedupe.1.jsonl`.**
- Produces: no new production symbol; an independently reviewable real-process proof that a fresh reviewer can run without reading module internals.

- [ ] **Step 1: Write the integration tests**

```rust
#[test]
fn a_key_survives_a_restart_without_a_second_spawn() {
    /* start device on a fresh <data>; call runs.exec {command:"printf",args:["x\\n"],
       idempotency_key:"k", wait:true}; record id; kill the process; start a NEW device on the SAME
       <data> and workspace; call the identical keyed runs.exec; assert the answer is exactly
       {id:<original>, state:"unknown", replayed:true} with no exit_code/stdout/duration;
       read the counter file through files.read and assert exactly one "x" line */
}
#[test]
fn the_ledger_contains_only_digests() {
    /* read <data>/runs-dedupe.jsonl from the test process; each line parses to exactly
       {v:1,key_sha256,request_sha256,id,accepted_at_ms}; digests are lowercase 64-hex;
       assert no "key"/"command"/"args"/"env" field appears */
}
#[test]
fn no_key_or_env_value_is_written_to_disk() {
    /* key "srm_key_secret", env TOKEN="srm_env_secret"; scan runs-dedupe.jsonl and
       runs-dedupe.1.jsonl; assert neither literal appears */
}
#[test]
fn an_evicted_key_is_no_longer_replayed() {
    /* 513 distinct keyed runs.exec calls with a tiny command; assert the oldest key's digest is
       absent from the current ledger text and a new call with that key is a fresh (non-replay) run */
}
```

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --test runs_restart --offline -j 2`
Expected: FAIL — test file absent.

- [ ] **Step 3: Create the test file**

Copy the harness shape from `mcp_client.rs`; kill the child on drop before restarting on the same `<data>` (the device's `device.lock` must be released first, as `single_instance.rs:1-30` proves); keep every write inside the temp dir; assert on wire values and file bytes, not on filenames alone. This test is `#[cfg(unix)]`; Windows-native behavior is `unexecuted`.

- [ ] **Step 4: Run tests to verify GREEN**

Run: same command as Step 2; then `PATH=/home/zss/.cargo/bin:$PATH cargo check --manifest-path device/Cargo.toml -p summrise-device --all-targets --target x86_64-pc-windows-gnu --offline -j 2` and the `x86_64-pc-windows-msvc` equivalent (compile-only; record as not a Windows-native run).

- [ ] **Step 5: Commit**

```bash
git add device/device/tests/runs_restart.rs
git commit -m "test(runs): prove restart-safe dedupe through the real MCP wire"
```

### Task 8: Whole-branch gate and review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-06-restart-safe-runs.md`
- Test: the note itself plus the whole-branch gate commands below

**Interfaces:**
- Consumes: Tasks 1–7 and their evidence paths; `final-review-runs.md:63-79,125` carry-forward table.
- Produces: a review note with the five Review Focus rows (test name + command + evidence), a seven-task status table with commits, the 64→512 bound table, the exact `unexecuted` list, and the carry-forward paragraph stating that the orphan-child/thread-fallback limitations still apply and must still reach hosted rollout and client-facing text.

- [ ] **Step 1: Write the failing check — the note does not exist**

Run: `test -f docs/superpowers/reviews/2026-12-06-restart-safe-runs.md`
Expected: FAIL.

- [ ] **Step 2: Run the whole-branch gate serially**

```bash
export PATH=/home/zss/.cargo/bin:$PATH
cd <worktree-root>
[ "$(ps -eo comm | grep -cE '^(cargo|rustc)$')" = 0 ]
scripts/check.sh
cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --test runs_restart --offline -j 2
cargo fmt --manifest-path device/Cargo.toml -p summrise-device -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets --offline -j 2 -- -D warnings
node scripts/check-activity-contract.mjs
node --test --test-concurrency=1 scripts/*.test.mjs
git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock   # expected: empty
```

Expected: every command exit 0; no `FAILED`; no `Cargo.toml`/`Cargo.lock` diff; no file written outside a temp dir or the review note.

- [ ] **Step 3: Write the review note**

Record each gate's actual output and counts. Explicitly record: (a) the boot-scoped 64-entry limit is replaced by a 512-row durable ledger with rotation eviction, so a retry after 512 distinct keyed accepts can still spawn again; (b) the detached-worker/orphan-child and thread-creation-fallback limitations from `final-review-runs.md:70,75` are **unchanged** and still must be carried into hosted rollout and client-facing text; (c) `unexecuted`: installed-device acceptance, Windows-native DACL enforcement (the Unix 0600 check is not a Windows proof), native helper, canary/Task 8, hosted and any merge/push/deploy. State plainly that a replay proves key/request provenance and the original id, not that the command succeeded or that output was complete.

- [ ] **Step 4: Verify the note**

Run: `test -f docs/superpowers/reviews/2026-12-06-restart-safe-runs.md && grep -c 'unexecuted' docs/superpowers/reviews/2026-12-06-restart-safe-runs.md`
Expected: exit 0 and a positive count.

- [ ] **Step 5: Commit**

```bash
git add docs/superpowers/reviews/2026-12-06-restart-safe-runs.md
git commit -m "docs(runs): record restart-safe dedupe gate and carry-forward"
```

---

## Task Ordering and Dependencies

| Lane | Tasks | Rule |
|---|---|---|
| Core ledger | T1 → T2 → T3 | T2 needs T1's row/codec; T3 needs T2's `DedupeLog`. One writer in `runs_dedupe.rs` for T1/T2, then `runs_live.rs` for T3. |
| Production wiring | T4 → T5 → T6 | All write `capabilities/runs.rs`; one writer, in this order. T4 needs T3's `LiveRuns::load`; T5 needs T4's wired constructors; T6 needs T4's honest replay. |
| Integration gate | T7 (after T4) | New file only; can run parallel with T5/T6, but the final assertion on eviction needs T2's cap. One writer. |
| Gate | T8 (after all) | Sole owner of the review note; serializes every heavy command. |

Parallel start: **T1 alone is the exact first task.** Once T1 lands, T2 can continue in the core lane; after T3, T4 opens the production lane and T7 can be written in a disjoint file while T5/T6 proceed. Every commit is independently reviewable: a reviewer can reject the digest-only ledger (T1/T2) without disturbing the `Runs` wiring (T4), and vice versa. No task performs merge, push, deploy or device acceptance.

## Known Risks

1. **A ledger write failure silently downgrading the guarantee.** If `push` fails but the run is spawned anyway, the restart-safety promise disappears with no signal. Mitigation: `AcceptOutcome::StoreUnavailable` is returned before any live mutation and before spawn (T3), mapped to the closed, typed `dedupe_unavailable` refusal (T4), and pinned by `an_unwritable_dedupe_log_refuses_before_any_reservation` and `a_dedupe_store_failure_declines_before_spawn`.
2. **At-rest secret leakage or false replay from the digest choice.** Storing the raw key or canonical request would put env values and credential-shaped args on disk; storing a digest changes the device's "full-string compare, no hash" rule. Mitigation: two domain-separated digests (T1) with the canonical tuple fixed at `runs.rs:555-563`; `a_request_digest_never_contains_an_env_value`, `the_ledger_contains_only_digests` and `no_key_or_env_value_is_written_to_disk` (T7); the live in-memory full-string comparison is untouched. A SHA-256 collision is the only false-replay path and is documented as such.
3. **Restart replay tempting a fabricated success.** A durable-only replay has no live `StatusPage`; the old `.expect("a replayed run is live")` would panic, and a careless fallback could return exit 0. Mitigation: T4 replaces the `expect` with an honest empty/unknown fallback, T5 pins the exact wire object `{id, state:"unknown", replayed:true}` and one-spawn count, T6 pins `runs.status` → `no_such_run`, and the review note states that only `runs.get <id>` proves a finished outcome.

Additional scope risks: (a) the 512-row bound deliberately leaves a much smaller but nonzero restart-spawn window — the review note must say so, not hide it; (b) the orphan-child and thread-fallback limitations from `final-review-runs.md:70,75` are **not** fixed here and must remain carry-forward obligations; (c) Windows DACL parity and installed-device proof remain `unexecuted` and must never be reported green; (d) this is a new `<data>` file beside `runs.jsonl`, so the Receipts workstream's read of `runs.jsonl` is unaffected and no durable-history shape changes.
