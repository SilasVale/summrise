# Verifiable Run Receipts — Device-Signed Export and Offline Verification Implementation Plan

> **STATUS (2026-12-01):** code-complete + APPROVED at `381aae22`; gate PASS; unpushed/unmerged; do not merge/push/deploy/contact device/run canary.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give an operator a device-signed receipt for a finished run and an independent offline verifier for it, so "this machine said it ran that command and here is the exact state it asserted" becomes a portable, tamper-evident fact — while a console observation, a missing device answer or an unknown result can never be rendered as a confirmed success.

**Architecture:** A pure, versioned, domain-separated canonical message and sign/verify pair lives in `summrise-core` (no I/O, no clock, no new dependency — same shape as `core/grant.rs`). A second binary in the existing `summrise-device` package reads `identity.key` and the durable `runs.jsonl`/`runs.1.jsonl` rows and issues a signed envelope; its `verify` subcommand, plus an independent Node/Ed25519 implementation of the same wire, let anybody check the envelope offline. Nothing in the device's MCP tool surface, registry, activity contract, console or panel changes — this is the spec's explicitly requested *offline export/verifier first* deliverable (`roadmap Task 5`), not a new control surface.

**Tech Stack:** Rust 2021 (`summrise-core`, `summrise-device`; existing `ed25519-dalek`, `serde`, `serde_json`, `sha2`, `summrise-mesh` only), Node 22 built-in `node:crypto` Ed25519 + `node:test`; no new crate, no `Cargo.lock` change, no new dependency.

**Spec:**
- `docs/superpowers/specs/2026-11-23-user-first-product-direction.md:67,79-83,112` — "可验证任务收据：核对结果来自哪个设备密钥、内容是否被改动…带领域分隔的设备签名、明确状态、可导出验证器"; the receipt carries device/task identity, authorization association, completion state, exit fact, output digest and truncation marker; **"缺少设备完成答复时不能伪造一张设备签名的成功收据"**; M2 standard: "篡改收据验签失败".
- `docs/superpowers/plans/2026-11-23-user-first-product-roadmap.md:85-95` — Task 5 (M2, public proof deferred): "先交付链下导出/验证器"; `:11` requires a separate plan for receipts, not a rewrite; `:32` Review Focus 5: "收据被篡改、仅有 Console 观察或缺少设备答复时，验证器不能显示设备确认成功".
- `docs/PRODUCT.md:31-44,61-65` — Session/Record nouns and pillar 3 ("record and brake"): evidence a person can attribute and verify.
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:14-23,45-52,58-66` — free selection by evidence; priorities 1–2 (authorization/data boundary, unknown results/data integrity); hard constraints: no claim of success for unknown, no push/merge/deploy, Windows-target/Linux portability preserved.
- Current code gap (verified by grep and reads, not re-derived): no receipt-signing module exists. `device/core/src/grant.rs:25-26,89-115` shows the canonical-message + Ed25519 pattern to copy; `device/device/src/identity.rs:124-130,156,200` loads the persistent seed; `device/device/src/enroll.rs:360-365` already signs a domain-separated message with it; `device/device/src/capabilities/runs.rs:191-221,546` is the durable row shape (`stdout_bytes`/`stderr_bytes` are observed lower bounds, previews are credential-scrubbed, bodies are never stored). `device/device/Cargo.toml:23,59-61,74,78` already has every dependency; `device/core/Cargo.toml` already has `ed25519-dalek`.

## Workstream choice and evidence

**Picked: device-signed run receipts with an offline verifier (M2 Task 5, receipt half)** — the highest-value named deliverable that is still unbuilt, is not operator-gated, and is fully verifiable on this Linux host with Rust unit/integration tests and a Node CLI.

- **Not candidates:** the five/seven APPROVED-but-unpushed branches (Kiln V1 + V1.1, Panel Stage 3 + Stage 4, Helper H1, console local trust) and Recoverable Runs (in flight, T1–T6 committed). Their closeouts reconcile every residual to either an operator action or a ruling: canary/Task 8 device acceptance, hosted deploy, Cloudflare Access, Windows-native supervision (`KILN-V11-CLOSURE.md:74-85`, `HELPER-H1-CLOSURE.md:36,56-58`, `CONSOLE-TRUST-CLOSURE.md:82-86`, `PANEL-STAGE3-CLOSURE.md:57-68`); Panel S4 M1 is a documentation omission in an already-ruled non-blocking Low (`final-review-panel-s4.md:67,72`). No unaddressed code debt remains named by those reviews. Hosted multi-tenant isolation is explicitly out of scope (`PRODUCT.md:25-27`, `CONSOLE-TRUST-CLOSURE.md:5-9`); merge/push/deploy/canary are OPERATOR-GATED and appear nowhere in this plan (`2026-12-02-integration-readiness.md:7-9,168`).
- **Real user value, not a speculative feature:** an operator who received a run id from an AI client can export a signed fact from the machine that performed it and hand it to somebody who has only the device's public key. Without it, "the console showed exit 0" is an unauditable screenshot. This is exactly the "可验证任务收据" row of the product direction and the named M2 completion standard "篡改收据验签失败".
- **Genuinely open:** the only `receipt` symbol in the tree is the transaction's declared-vs-observed receipt (`device/device/src/txns.rs:74-119`); it is neither signed nor exportable, and no verifier exists. The grant signature (`core/grant.rs`) signs *console permission*, not *device results*, and cannot stand in for a receipt.
- **Honest by construction:** the durable row stores no output bodies (`runs.rs:191-221`), so v1 signs a digest of the **scrubbed preview** only, with `output_scope = "scrubbed-preview-v1"` and the observed byte counts labelled lower bounds. No verifier may display "full output integrity". A receipt cannot be issued without the device's owner-only key; a console-observed run with no device row yields a refusal, never a signed success.
- **Independent of all unmerged work:** verified by intersecting the planned file list with `git diff --name-only 8a6092cf...<branch>` for all seven branches. Zero overlap except a *different hunk* of `device/device/Cargo.toml` (the branches add one `cap-std` line at `:54` for `files.list`; this plan adds `[[bin]]` entries after `[package]`). `device/Cargo.lock` is unchanged because no dependency is added.

## Dependency and execution precondition

Written against **`main` HEAD `8a6092cfbff379968ee644c306090ce41867778a`**, deliberately not against any unpushed branch: the workstream consumes no in-flight interface and blocks nobody. Create a fresh worktree `.superpowers/worktrees/verifiable-receipts`, branch `feat/verifiable-receipts`, with `superpowers:using-git-worktrees` before Task 1. Do not touch `.superpowers/worktrees/panel-stage4`, `recoverable-runs`, `panel-stage3`, `console-trust`, any `helper-*`/`kiln-*`, or the dirty main worktree. If the operator later integrates the approved branches into `main`, rebase: the only expected text overlap is the independent `[[bin]]` hunk in `device/device/Cargo.toml`; no semantic conflict is expected. **Do not merge, push, deploy, touch a device, or perform canary/Task 8 steps in this workstream.**

Shared host discipline: before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; `export PATH=/home/zss/.cargo/bin:$PATH`; `--offline -j 2`; never `--release`; run cargo with `--manifest-path device/Cargo.toml` from the worktree root; run Node with `--test-concurrency=1`. No command output, file content, token, seed or id becomes an evidence file. Every Windows-native/device-native/hosted case is recorded `unexecuted`, never green. Write scopes are single-owner per commit: `core/src/receipt.rs` + `core/src/lib.rs` T1 then T2; `device/Cargo.toml` + `src/bin/summrise-receipt.rs` T3 then T4; `scripts/verify-receipt.mjs` + `.test.mjs` T5; `tests/receipt_wire.rs` + fixture T6; `tests/receipt_honesty.rs` T7; review note T8.

## Global Constraints

- Wire v1 only: envelope `{"v":1,"facts":{...},"signature":"<128 lowercase hex>"}`; `serde(deny_unknown_fields)` on both envelope and facts; unknown `v`, unknown `output_scope` or any malformed field is a typed refusal, never a default.
- Canonical message is one domain line `summrise-receipt-v1` followed by fixed-order records `name=<byte-len>:<utf8 value>` separated by `\n`. Lengths are decimal ASCII with no leading zeros; values may contain `\n` and are consumed by length, never by line splitting. Hex fields are lowercase, numbers canonical (no `+`, no leading zeros, `i32` range). This is the single byte sequence both Rust and Node sign/verify; no JSON re-serialisation is a substitute.
- Signing identity is the device's existing `<data>/identity.key` Ed25519 seed (`identity.rs:24-28,124-130`), read with owner-only enforcement; a missing, malformed or world-readable key is a refusal. **No key is minted by this tool.** The verifying key is the device id (hex public key), supplied by the caller — no key download, no trust-on-first-use.
- Output integrity claim is bounded: `output_scope = "scrubbed-preview-v1"` and `output_sha256` = SHA-256 over `<len>:<stdout_preview><len>:<stderr_preview>`; `stdout_bytes`/`stderr_bytes` are the row's observed lower bounds; `truncated` is true when either preview is shorter than its observed byte count. Nothing may claim the full output was captured or that a command "worked".
- State vocabulary is closed: `succeeded` (exit 0, not timed out), `failed` (non-zero exit), `timed_out`, `unknown` (no exit status and not timed out). `unknown` is never rendered as `succeeded`, empty or stopped. A signature proves only that this device key asserted these facts — not that the command logic was correct, that the machine was not compromised, or that output was complete.
- No authorization is fabricated: the durable run row carries no token id, so `requested_by` is `"-"` and the envelope's `authorization` is `"not-recorded-v1"`; the verifier says "no grant asserted in this receipt; see the audit". No console observation can become a device-signed receipt.
- No new dependency, no `Cargo.toml` version/manifest change beyond the two `[[bin]]` entries, no `Cargo.lock` change, no MCP tool/registry/activity-contract/console/panel change, no persisted artifact other than the caller-chosen receipt file, no push/merge/deploy/canary/device step.
- CLI exit codes, mirrored in Node: `0` verified (including an honest `unknown`), `1` refused (bad signature, tampered/malformed envelope), `2` usage or I/O error. Refusals name a next action and never echo a seed, a path or raw bytes.

## Review Focus

These five inputs are what the spec implies but the existing happy path never exercises. Each is pinned by a named test in the owning task.

- A receipt's command or exit code is changed by one byte after signing → signature fails, no verdict is printed → T2 `a_tampered_command_fails_verification`, T4 `a_tampered_receipt_exits_1_and_prints_no_command`, T5 `a_tampered_field_is_refused_by_the_node_verifier`.
- A receipt is presented with another device's key, or is claimed to cover full output → refused, never "device confirmed" → T2 `a_signature_from_another_key_fails`, `a_full_output_digest_claim_is_refused`, T5 `a_full_output_claim_from_the_node_cli_is_refused`.
- The run ended by signal / no device answer exists / result unknown → verifier shows `unknown` with an explicit next action, never `succeeded`, empty or `0` → T2 `a_valid_unknown_receipt_never_renders_success`, T4 `an_unknown_state_exits_0_with_an_honest_sentence`, T7 `a_missing_run_id_is_refused_without_a_receipt`.
- The command contains a credential shape or a newline, and the row's preview is truncated → canonical bytes stay unambiguous and no secret or output body leaks into the verdict → T1 `a_multiline_command_has_one_canonical_byte_sequence`, T7 `an_error_never_echoes_a_secret_a_path_or_raw_bytes`, T6 `the_committed_fixture_verifies_in_both_languages`.
- The identity key is absent or world-readable, or the durable row is malformed → refusal by name with no minted key and no invented facts → T3 `a_missing_or_insecure_identity_key_is_refused`, `malformed_history_rows_are_skipped_like_the_device_reader`, T7 `the_device_key_is_never_written_or_echoed`.

---

## File Structure

| File | Responsibility |
|---|---|
| `device/core/src/receipt.rs` (new) | Pure facts, canonical bytes, sign/verify, verdict wording; no I/O or clock. |
| `device/core/src/lib.rs` (`pub mod receipt;` + re-export) | Makes the pure receipt contract linkable by the CLI. |
| `device/device/Cargo.toml` (two `[[bin]]` entries) | Declares the second binary explicitly; no dependency change. |
| `device/device/src/bin/summrise-receipt.rs` (new) | The I/O edge: owner-only key read, bounded history read, digest, `issue`/`verify` subcommands. |
| `device/device/tests/receipt_cli.rs`, `receipt_wire.rs`, `receipt_honesty.rs` (new) | Real-binary acceptance, cross-language fixture, honesty/privacy gate. |
| `scripts/verify-receipt.mjs`, `scripts/verify-receipt.test.mjs` (new) | Independent Node verifier and its tests; the offline artifact a third party can run. |
| `scripts/fixtures/receipt-v1.json` (new) | One committed signed envelope pinned byte-for-byte by both languages. |
| `docs/superpowers/reviews/2026-12-05-verifiable-receipts.md` (new, T8) | Review Focus table, gate evidence, `unexecuted` list, carry-forward. |

---

### Task 1: Receipt facts and the canonical byte sequence

**Files:**
- Create: `device/core/src/receipt.rs`
- Modify: `device/core/src/lib.rs:12-14` (add `pub mod receipt;` and a `pub use receipt::{...}` line beside the existing module declarations)
- Test: inline `#[cfg(test)] mod tests` in `device/core/src/receipt.rs`

**Interfaces:**
- Consumes: `ed25519-dalek = "2"` already in `device/core/Cargo.toml`; no other crate.
- Produces: `ReceiptFacts` (serde `Serialize`/`Deserialize`, `deny_unknown_fields`) with fields `device_id: String`, `run_id: String`, `command: String`, `args: Vec<String>`, `exit_code: Option<i32>`, `timed_out: bool`, `duration_ms: u64`, `started_at_ms: u64`, `stdout_bytes: u64`, `stderr_bytes: u64`, `output_sha256: Option<String>`, `output_scope: OutputScope`, `truncated: bool`, `requested_by: String`, `issued_at_ms: u64`; `OutputScope` = `ScrubbedPreviewV1 | None`; `canonical_message(&ReceiptFacts) -> Result<String, ReceiptError>`; `ReceiptError` closed enum with `BadValue(&'static str) | UnsupportedVersion | UnknownOutputScope | BadSignature`.

The canonical byte sequence is fixed and must be implemented exactly: line 1 is `summrise-receipt-v1`; then, in this order, records `device=`, `run=`, `command=`, `exit=`, `timed_out=`, `duration_ms=`, `started_at_ms=`, `stdout_bytes=`, `stderr_bytes=`, `output_sha256=`, `output_scope=`, `truncated=`, `requested_by=`, `issued_at_ms=`; the `args` record carries the count first and then one `<len>:<arg>` record per argument immediately after `command=`. Each record is `name=<decimal byte len>:<utf8 value>` followed by `\n`. `exit=` is `"none"` or a canonical decimal `i32`; `output_sha256=` is 64 lowercase hex or `"none"`. Validate before encoding: ids 1..=128 visible ASCII, command 1..=8192 bytes, each arg 1..=4096 bytes, at most 32 args, hex lowercase, numbers canonical, and `output_scope == None` requires `output_sha256.is_none()`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_multiline_command_has_one_canonical_byte_sequence() {
    let mut facts = facts();
    facts.command = "echo one\necho two".to_owned();
    let bytes = canonical_message(&facts).expect("valid facts");
    assert!(bytes.starts_with("summrise-receipt-v1\n"));
    assert_eq!(bytes.matches("command=").count(), 1);
    assert_eq!(canonical_message(&facts).unwrap(), bytes, "no map-order drift");
}

#[test]
fn a_canonical_message_is_domain_separated_from_a_grant() {
    assert!(!canonical_message(&facts()).unwrap().contains("grant\n"));
}

#[test]
fn an_unknown_output_scope_is_refused() {
    // serde_json of `output_scope: "full"` must be Err, never a defaulted ScrubbedPreviewV1
    assert!(serde_json::from_str::<ReceiptFacts>(&facts_json_with_scope("full")).is_err());
}
#[test]
fn a_control_character_in_an_id_is_refused() {
    let mut f = facts(); f.run_id = "run\nid".to_owned();
    assert!(matches!(canonical_message(&f), Err(ReceiptError::BadValue(_))));
}
#[test]
fn a_fact_over_the_length_cap_is_refused() {
    let mut f = facts(); f.command = "x".repeat(8193);
    assert!(matches!(canonical_message(&f), Err(ReceiptError::BadValue(_))));
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2 receipt::`
Expected: FAIL — `receipt` does not exist yet.

- [ ] **Step 3: Implement the types and `canonical_message`**

One pass over the field list in the fixed order above; encode lengths with `value.as_bytes().len()`, not character count. Keep all validation in one `validate()` called by `canonical_message`; no clock, file or network call in this module.

- [ ] **Step 4: Run the tests to verify they pass**

Run: same command as Step 2.
Expected: all five tests PASS; `cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2` green.

- [ ] **Step 5: Commit**

```bash
git add device/core/src/receipt.rs device/core/src/lib.rs
git commit -m "feat(receipt): add versioned canonical facts for device-signed run receipts"
```

### Task 2: Sign, verify and honest verdict wording

**Files:**
- Modify: `device/core/src/receipt.rs`
- Test: inline `#[cfg(test)] mod tests` in the same file

**Interfaces:**
- Consumes: `ReceiptFacts`, `canonical_message`, `ReceiptError` from Task 1.
- Produces: `ReceiptEnvelope { v: u8, facts: ReceiptFacts, signature: String }`; `sign(facts: &ReceiptFacts, key: &ed25519_dalek::SigningKey) -> ReceiptEnvelope`; `verify(envelope: &ReceiptEnvelope, key: &ed25519_dalek::VerifyingKey) -> Result<ReceiptVerdict, ReceiptError>`; `ReceiptVerdict` with `state: ReceiptState` (`Succeeded | Failed | TimedOut | Unknown`), `signature_valid: bool`, `output_integrity: OutputIntegrity` (`PreviewOnly | None`), `sentence(&self) -> String`. State is derived in one pure function: `Some(0) & !timed_out => Succeeded`, `Some(n) => Failed`, `timed_out => TimedOut`, otherwise `Unknown`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_tampered_command_fails_verification() {
    let mut envelope = signed(facts());
    envelope.facts.command.push('!');
    assert_eq!(verify(&envelope, &key()).unwrap_err(), ReceiptError::BadSignature);
}

#[test]
fn a_signature_from_another_key_fails() { /* other VerifyingKey => BadSignature */ }
#[test]
fn a_valid_unknown_receipt_never_renders_success() {
    let mut f = facts(); f.exit_code = None; f.timed_out = false;
    let verdict = verify(&sign(&f, &key()), &key()).unwrap();
    assert_eq!(verdict.state, ReceiptState::Unknown);
    assert!(!verdict.sentence().to_lowercase().contains("succeeded"));
    assert!(verdict.sentence().contains("not confirmed"));
}
#[test]
fn a_full_output_digest_claim_is_refused() { /* OutputScope::None with Some(digest) => Err */ }
#[test]
fn an_envelope_with_an_extra_field_is_refused() { /* serde_json extra key => Err */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2 receipt::`
Expected: FAIL — `sign`/`verify` absent.

- [ ] **Step 3: Implement signing and verification**

`sign` signs `canonical_message(facts).as_bytes()` with `Signer::sign` and hex-encodes 64 bytes; `verify` validates the envelope via `canonical_message`, decodes exactly 128 hex characters (either case accepted on input, stored lowercase), and uses `VerifyingKey::verify_strict`. Build the sentence from the derived state only; never interpolate command, digest or a path into it.

- [ ] **Step 4: Run the tests to verify they pass**

Run: same command as Step 2.
Expected: five new tests PASS; the Task 1 tests remain green.

- [ ] **Step 5: Commit**

```bash
git add device/core/src/receipt.rs
git commit -m "feat(receipt): sign and verify receipts with honest state wording"
```

### Task 3: `issue` — sign a receipt from durable history

**Files:**
- Modify: `device/device/Cargo.toml:1-7` (add `[[bin]] name = "summrise-device" path = "src/main.rs"` and `[[bin]] name = "summrise-receipt" path = "src/bin/summrise-receipt.rs"` immediately after `[package]`; do not change any dependency)
- Create: `device/device/src/bin/summrise-receipt.rs`
- Test: inline `#[cfg(test)] mod tests` in the new binary

**Interfaces:**
- Consumes: `summrise_core::receipt::{ReceiptFacts, OutputScope, sign, ReceiptError}`; `summrise_mesh::keys::{hex_decode, hex_encode}`; `ed25519_dalek::SigningKey`; `sha2::{Sha256, Digest}`; `serde_json`. Reads the stable durable row shape of `device/device/src/capabilities/runs.rs:191-221` with a local `#[serde(deny_unknown_fields = false, default)] RunRow`.
- Produces: `fn read_identity(data: &Path) -> Result<SigningKey, IssueError>` (refuses missing, malformed, non-regular and Unix-mode-looser-than-0600 key; never mints); `fn read_row(data: &Path, id: &str) -> Result<Option<RunRow>, IssueError>` (8 MiB cap per file, newest-first `runs.jsonl` then `runs.1.jsonl`, skip empty and malformed lines exactly like `runs.rs:811-823`); `fn facts_from(row: &RunRow, device_id: &str, issued_at_ms: u64, command: &str) -> Result<ReceiptFacts, IssueError>`; CLI `issue --data <dir> --id <run> [--out <path>]`.

`facts_from` sets `requested_by = "-"`, `output_scope = ScrubbedPreviewV1`, `output_sha256 = Some(hex(Sha256(len-prefixed stdout_preview || stderr_preview)))`, `truncated = stdout_bytes > stdout_preview.len() || stderr_bytes > stderr_preview.len()`. The observed byte counts are copied verbatim and never renamed "complete".

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn an_unknown_id_is_refused_without_a_receipt() {
    let dir = temp_data_with_key_and_one_run();
    assert!(read_row(&dir, "run-never-started").unwrap().is_none());
    assert!(facts_from(&row, "ab".repeat(32), 1_700_000_000_000, "echo hi").is_ok());
    assert!(read_row(&dir, "run-never-started").unwrap().is_none(), "no invented facts");
}

#[test]
fn a_missing_or_insecure_identity_key_is_refused() {
    let dir = empty_dir();
    assert!(matches!(read_identity(&dir), Err(IssueError::Identity(_))));
    // a second fixture writes 0644 bytes and asserts the same refusal on Unix
}

#[test]
fn malformed_history_rows_are_skipped_like_the_device_reader() {
    // "garbage\n{valid row}\n" => exactly one row, id matches
}

#[test]
fn the_digest_covers_only_the_scrubbed_preview() {
    let facts = facts_from(&row_with_preview("Bearer srm_secret"), ...).unwrap();
    assert_eq!(facts.output_scope, OutputScope::ScrubbedPreviewV1);
    assert_eq!(facts.output_sha256.unwrap().len(), 64);
    assert!(facts.truncated);
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-receipt --offline -j 2`
Expected: FAIL — binary/functions absent.

- [ ] **Step 3: Implement the key/history readers and `issue`**

Use `std::fs` with an explicit `#[cfg(unix)]` mode check; on Windows note `unexecuted` for DACL enforcement rather than inventing a check. Print the envelope as one JSON line to stdout, or to `--out` with owner-only creation; no other stdout on success.

- [ ] **Step 4: Run the tests to verify they pass**

Run: same command as Step 2.
Expected: four new tests PASS; `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` remains green (two binaries must coexist).

- [ ] **Step 5: Commit**

```bash
git add device/device/Cargo.toml device/device/src/bin/summrise-receipt.rs
git commit -m "feat(receipt): issue device-signed receipts from durable run history"
```

### Task 4: `verify` — real-binary offline verdict

**Files:**
- Modify: `device/device/src/bin/summrise-receipt.rs`
- Create: `device/device/tests/receipt_cli.rs`
- Test: `device/device/tests/receipt_cli.rs`

**Interfaces:**
- Consumes: `summrise_core::receipt::{ReceiptEnvelope, verify, ReceiptVerdict}`; the `issue` output shape from Task 3.
- Produces: CLI `verify --receipt <path> --device <64 lowercase hex> [--json]`, using `env!("CARGO_BIN_EXE_summrise-receipt")` in the integration test; stdout on success is the verdict sentence plus the fields `state`, `signature`, `device_id`, `run_id`, `output_integrity`, `authorization: "not-recorded-v1; see the audit"` — **never** `facts.command`, `facts.args`, a digest or an output body. Exit `0` verified, `1` refused, `2` usage/I/O.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_valid_receipt_exits_0_with_an_honest_sentence() { /* issue -> verify, assert state=succeeded */ }
#[test]
fn a_tampered_receipt_exits_1_and_prints_no_command() {
    // change one byte in facts.command, assert status.code()==Some(1)
    // assert!(!stdout.contains("Bearer")), assert!(!stdout.contains("echo "));
}
#[test]
fn a_wrong_key_exits_1() { /* a different valid pubkey hex => 1 */ }
#[test]
fn an_unknown_state_exits_0_with_an_honest_sentence() { /* "not confirmed", no "succeeded" */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2`
Expected: FAIL — `verify` subcommand absent.

- [ ] **Step 3: Implement `verify` and the exit-code mapping**

Parse with `serde_json::from_str::<ReceiptEnvelope>` (unknown fields are a refusal), decode the caller's public key with `hex_decode` + `VerifyingKey::from_bytes`, then call core `verify`. Print only the verdict fields listed above; on refusal print one sentence naming the next action ("re-export the receipt from the device" / "check the device public key"), with no path or raw bytes.

- [ ] **Step 4: Run the tests to verify they pass**

Run: same command as Step 2.
Expected: four tests PASS; a direct `cargo run --manifest-path device/Cargo.toml -p summrise-device --bin summrise-receipt --offline -j 2 -- --help` lists both subcommands.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/bin/summrise-receipt.rs device/device/tests/receipt_cli.rs
git commit -m "feat(receipt): add offline verify subcommand with honest exit codes"
```

### Task 5: Independent Node verifier

**Files:**
- Create: `scripts/verify-receipt.mjs`
- Create: `scripts/verify-receipt.test.mjs`
- Test: `scripts/verify-receipt.test.mjs`

**Interfaces:**
- Consumes: the wire contract of Tasks 1–2 only (never Rust code). `node:crypto` `createPublicKey` with the fixed Ed25519 SPKI prefix `302a300506032b6570032100` + the 32 raw public-key bytes, and `crypto.verify(null, Buffer.from(message, "utf8"), keyObject, signatureBuffer)`.
- Produces: exported `canonicalMessage(facts)`, `verifyEnvelope(envelopeHexOrObject, deviceIdHex)`, `verdictSentence(verdict)`; CLI `node scripts/verify-receipt.mjs verify --receipt <path> --device <hex>` with the same `0/1/2` exit codes as Task 4.

The Node `canonicalMessage` rebuilds the exact fixed record order from Task 1, using `Buffer.byteLength(value, "utf8")` for each length, validating lowercase hex/canonical numbers, and refusing unknown fields or a full-output claim. It must not call Rust, read the device key, or trust any field before the signature verifies.

- [ ] **Step 1: Write the failing tests**

```js
test("a verified envelope prints state and no command", () => { /* valid fixture */ });
test("a tampered field is refused by the node verifier", () => { /* one byte in command */ });
test("a full output claim from the node cli is refused", () => { /* scope=full */ });
test("an unknown state is never printed as success", () => { /* state=unknown */ });
test("exit codes are 0/1/2", () => { /* spawnSync on the CLI */ });
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs`
Expected: FAIL — module absent.

- [ ] **Step 3: Implement the verifier and CLI**

Build the message with the fixed record list (count/args records after `command=`), verify with the SPKI key, and print only verdict fields. Refusals exit 1 with a next-action sentence; usage/I/O errors exit 2.

- [ ] **Step 4: Run the tests to verify they pass**

Run: same command as Step 2.
Expected: five tests PASS; no test spawns Chromium.

- [ ] **Step 5: Commit**

```bash
git add scripts/verify-receipt.mjs scripts/verify-receipt.test.mjs
git commit -m "feat(receipt): add an independent offline Node verifier"
```

### Task 6: Cross-language parity fixture

**Files:**
- Create: `scripts/fixtures/receipt-v1.json`
- Create: `device/device/tests/receipt_wire.rs`
- Modify: `scripts/verify-receipt.test.mjs` (add the fixture assertion)
- Test: both files above

**Interfaces:**
- Consumes: `sign` with a fixed seed `[0x5a; 32]`; fixed facts including a multiline command and one credential-shaped token in a *scrubbed* preview; `canonical_message` from Task 1; Node verifier from Task 5.
- Produces: one committed envelope whose signature hex is asserted by Rust and verified by Node.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn the_committed_fixture_verifies_and_matches_the_canonical_bytes() {
    let envelope: ReceiptEnvelope = serde_json::from_str(include_str!("../../../scripts/fixtures/receipt-v1.json")).unwrap();
    let key = SigningKey::from_bytes(&[0x5a; 32]);
    assert_eq!(verify(&envelope, &key.verifying_key()).unwrap().state, ReceiptState::Succeeded);
    assert_eq!(envelope.signature, "<the exact 128-hex string written to the fixture in Step 3>");
}
```

```js
test("the committed fixture verifies in both languages", () => {
  // verifyEnvelope(fixture, fixture.facts.device_id) -> signature "verified"
});
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_wire --offline -j 2` and `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs`
Expected: FAIL — fixture absent.

- [ ] **Step 3: Generate the fixture once and commit it**

Generate with the fixed seed via a one-off `cargo run ... issue` against a fixture data dir, then paste the exact JSON; the test is the guard against later regeneration drift. The fixture contains no real key, path or secret.

- [ ] **Step 4: Run the tests to verify they pass**

Run: both commands from Step 2.
Expected: Rust and Node both PASS on the same bytes and signature.

- [ ] **Step 5: Commit**

```bash
git add scripts/fixtures/receipt-v1.json device/device/tests/receipt_wire.rs scripts/verify-receipt.test.mjs
git commit -m "test(receipt): pin a Rust/Node cross-language signed fixture"
```

### Task 7: Honesty and privacy gate

**Files:**
- Create: `device/device/tests/receipt_honesty.rs`
- Modify: `scripts/verify-receipt.test.mjs` (two assertions)
- Test: both files above

**Interfaces:**
- Consumes: both CLIs from Tasks 3–5 and the fixture from Task 6.
- Produces: no new production symbol; a reviewable gate for the Review Focus lines that are not yet tested.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_missing_run_id_is_refused_without_a_receipt() { /* issue for unknown id => exit 1, no .json */ }
#[test]
fn the_device_key_is_never_written_or_echoed() { /* no key bytes in stdout/stderr/created file */ }
#[test]
fn an_error_never_echoes_a_secret_a_path_or_raw_bytes() { /* "Bearer srm_*" preview and /tmp path absent */ }
```

```js
test("the node verifier never prints a command or output body", () => { /* fixture has multiline command */ });
test("a console-only claim cannot be signed", () => { /* no --sign/--key option exists in the CLI */ });
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_honesty --offline -j 2` and `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs`
Expected: FAIL — gate file/assertions absent.

- [ ] **Step 3: Implement the missing refusals/wording**

Add the secret/path scrub to refusal sentences and the no-key-file guarantee to `verify` (it accepts only a public key hex); no new production behaviour beyond what Global Constraints already require.

- [ ] **Step 4: Run the tests to verify they pass**

Run: both commands from Step 2.
Expected: all PASS; no test writes outside a temp dir and no fixture carries a real identity.

- [ ] **Step 5: Commit**

```bash
git add device/device/tests/receipt_honesty.rs scripts/verify-receipt.test.mjs device/device/src/bin/summrise-receipt.rs scripts/verify-receipt.mjs
git commit -m "test(receipt): pin honesty and privacy refusals across both verifiers"
```

### Task 8: Whole-branch gate and review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-05-verifiable-receipts.md`
- Test: the note itself plus the whole-branch gate commands below

**Interfaces:**
- Consumes: all seven prior tasks; no new production symbol.
- Produces: a review note with the five Review Focus rows, exact commands/exit codes, test counts, the `unexecuted` list, and a carry-forward section.

- [ ] **Step 1: Write the failing check — the note does not exist**

Run: `test -f docs/superpowers/reviews/2026-12-05-verifiable-receipts.md`
Expected: FAIL.

- [ ] **Step 2: Run the whole-branch gate**

```bash
export PATH=/home/zss/.cargo/bin:$PATH
cd <worktree-root>
[ "$(ps -eo comm | grep -cE '^(cargo|rustc)$')" = 0 ]
cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-receipt --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_wire --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_honesty --offline -j 2
cargo fmt --manifest-path device/Cargo.toml -p summrise-core -p summrise-device -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-core -p summrise-device --all-targets --offline -j 2 -- -D warnings
node --test --test-concurrency=1 scripts/verify-receipt.test.mjs
node scripts/check-architecture.mjs
git diff --name-only 8a6092cf...HEAD -- device/Cargo.lock   # expected: empty
```

Expected: every command exit 0; `Cargo.lock` diff empty; no command writes a secret or an evidence payload into the tree.

- [ ] **Step 3: Write the review note**

Record each gate's actual output/counts, the five Review Focus verdicts with test names, and the explicit `unexecuted` list: Windows-native identity DACL enforcement, installed-device acceptance, console/UI integration, canary/Task 8, hosted service and any merge/push/deploy. State plainly that a verified signature proves key provenance and record integrity only, not command correctness or output completeness.

- [ ] **Step 4: Verify the note**

Run: `test -f docs/superpowers/reviews/2026-12-05-verifiable-receipts.md && grep -c 'unexecuted' docs/superpowers/reviews/2026-12-05-verifiable-receipts.md`
Expected: exit 0 and a positive count.

- [ ] **Step 5: Commit**

```bash
git add docs/superpowers/reviews/2026-12-05-verifiable-receipts.md
git commit -m "docs(receipt): record the offline verifier gate and honest coverage"
```

---

## Task Ordering and Dependencies

| Lane | Tasks | Rule |
|---|---|---|
| Pure core | T1 → T2 | T2 cannot start until the canonical record order in T1 is fixed; this is the only hard dependency. |
| CLI | T3 → T4 | Both write `summrise-receipt.rs`; one writer, in order. T3 needs T1's types; T4 needs T2's `verify`. |
| Node | T5 (after T1), T6 (after T2 + T5), T7 (after T4 + T5) | T5 may be written from the Task 1 wire spec while T3/T4 run in parallel; the fixture needs both implementations; the honesty gate needs both CLIs. |
| Gate | T8 (after all) | One writer for the review note. |

Parallel start: T1 alone is the exact first task. Once T1 lands, T3 and T5 can run in parallel lanes (no shared file: `device/device/*` vs `scripts/*`); T2 joins the core lane. Each commit is independently reviewable: a reviewer can reject T5's canonical-byte implementation without affecting T3's CLI, and vice versa. No task performs merge, push, deploy or device acceptance.

## Known Risks

1. **Canonical-byte drift between Rust and Node** — the highest technical risk: a byte-length-vs-character-length mistake, a leading zero, uppercase hex, or a different arg-record order makes every Node verification fail while Rust passes. Mitigation: the fixed record list in Task 1 is copied verbatim into Task 5, and Task 6 pins one signed envelope that both languages must accept byte-for-byte.
2. **Durable-row shape coupling** — the CLI intentionally reads `runs.jsonl` without depending on the device crate, so a future change to `device/device/src/capabilities/runs.rs:191-221` could silently change what a receipt asserts. Mitigation: `RunRow` mirrors the exact field list, malformed rows are skipped with the device's own rule (`runs.rs:811-823`), and the committed fixture plus `receipt_wire.rs` fail loudly if the shape or digest changes. The in-flight Recoverable Runs plan explicitly leaves the durable shape byte-identical, so no conflict is expected.
3. **Honesty/privacy failure** — a command containing a credential, a host path in an error, or an `unknown` state rendered as success would be a product-level defect even with a valid signature. Mitigation: the verifier prints verdict fields only (no command, args, digest or output body), previews are credential-scrubbed before digesting, full-output integrity is never claimed, and Task 7 pins all of it with real-binary tests.

Additional scope risks: (a) the CLI is an export/verifier rather than an MCP tool — deliberate, because the roadmap asks for "链下导出/验证器" first and adding a tool would collide with the in-flight runs/activity-contract branches; (b) Windows identity DACL parity and installed-device proof remain **unexecuted / operator-gated** and must never be reported green; (c) a receipt is verifiable proof of *who asserted what*, not proof the command was useful or the machine uncompromised — the review note must say so.
