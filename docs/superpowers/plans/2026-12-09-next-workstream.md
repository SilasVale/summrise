# Offline Receipt Verifier Hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the code-shaped obligations that the Receipts T7 review left for T8 — a bounded read in both offline verifiers, one CLI exit-code contract that Rust and Node actually share, and black-box proof that a missing or world-readable device key is refused — so the "portable, tamper-evident fact" promise fails closed on hostile input instead of reading an unbounded file or disagreeing with itself about usage.

**Architecture:** All changes stay at the verifier edges. The Rust `summrise-receipt` binary gains a pure, capped UTF-8 reader and uses it in `verify_receipt`; the independent Node `verify-receipt.mjs` gains the identical cap and strict UTF-8 decode; both map bare/help invocation to usage exit 2 on stderr; Rust black-box tests pin the identity-key refusals the T3 unit test could not cover; a small cross-language CLI matrix gate keeps the two implementations honest later. The signing core, wire v1, fixture, MCP surface, durable history, console and panel are untouched.

**Tech Stack:** Rust 2021 (`summrise-device` binary target only; `std::io::Read::take`, existing `VerifyError`, no new crate), Node 22 built-in `node:fs`/`node:test`/`node:child_process`/`TextDecoder`, real-binary integration tests via `env!("CARGO_BIN_EXE_summrise-receipt")`. No `Cargo.toml`/`Cargo.lock` change, no new dependency.

**Spec:**
- `.superpowers/sdd/review-receipts-t7.md:58-65` — the authoritative T8 obligation list. `:61` bounded `verify` read: `summrise-receipt.rs:458` still uses `fs::read_to_string`; obligation is `RECEIPT_READ_BYTES` + `read_capped` + typed `VerifyError::Io` if the verifier is ever wrapped in a service. `:62` bare invocation exits 0 (Rust `summrise-receipt.rs:535-538`) vs 2 (Node `verify-receipt.mjs:368`); obligation is to change both arms together. `:64` missing/world-readable key refusal only T3 in-process unit-tested; obligation is a black-box CLI check. `:63` Windows DACL, installed device, console UI, canary/hosted and merge/push/deploy stay on the `unexecuted` list.
- `docs/superpowers/plans/2026-12-05-next-workstream.md:43` — Global Constraint: "CLI exit codes, mirrored in Node: `0` verified (including an honest `unknown`), `1` refused (bad signature, tampered/malformed envelope), `2` usage or I/O error." The current Rust bare-invocation exit 0 violates this literal contract.
- `docs/superpowers/plans/2026-12-05-next-workstream.md:36-42` — wire v1, domain separation, owner-only identity, bounded integrity claim, closed state vocabulary, no fabricated authorization, no new dependency. This plan changes none of them.
- `docs/superpowers/specs/2026-11-23-user-first-product-direction.md:67,83` — "可验证任务收据…可导出验证器"; a signature proves provenance and record integrity, not command correctness or output completeness. A verifier that reads an unbounded hostile file or reports a different exit code in its two implementations undermines that promise.
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:45-52,58-66` — priority 1–2 (authorization/data boundary, data integrity); hard constraints: no unknown-as-success, no secret/path/raw byte in output, no push/merge/deploy, Linux portability preserved.
- Current code gap (read at `feat/verifiable-receipts` tip `809f16fa`, not re-derived): `device/device/src/bin/summrise-receipt.rs:458` is unbounded `fs::read_to_string`; `:535-538` prints `USAGE` to stdout and `return`s (exit 0); `VerifyError::{Receipt,Key,Usage,Io}` at `:372-381` already has the typed I/O arm. `scripts/verify-receipt.mjs:382` is unbounded `readFileSync(..., 'utf8')`; `:364-367` returns 0 for help; `:368` already returns 2 for bare/unknown verb; `NEXT_ACTION` at `:43-54` already has path-free `usage` and `io` sentences. `device/device/tests/receipt_cli.rs:19-85` supplies the real-binary `Fixture` (`run`, `write_key`, `write_row`, `issue_to`); `scripts/verify-receipt.test.mjs:20-70` supplies `CLI`, `signedEnvelope`, `facts`, `runCli`. `scripts/fixtures/receipt-v1.json` is the byte-pinned cross-language envelope.

## Workstream choice and evidence

**Picked: close the Receipts T7 review's code-shaped T8 obligations (bounded verifier reads, Rust↔Node exit parity, black-box key refusal).**

- **Real, named, unaddressed debt.** `review-receipts-t7.md:58-65` calls each of these a "T8 obligation" and explicitly defers it: unbounded `verify` read (`:61`), the Rust/Node bare-invocation exit mismatch that contradicts the plan's own exit-code contract (`:62`), and the absence of a black-box key-refusal test (`:64`). None is fixed by the in-flight workstreams: Receipts T8 is a gate-and-note task; Restart-safe Runs touches `runs_live.rs`/`runs_dedupe.rs`/`capabilities/runs.rs`; Honest Journal Rows touches `mcp.rs`/`capabilities/journal.rs`; Console Run Recovery touches `device/console/*`.
- **Genuine user value, not a speculative feature.** The offline verifier is the artifact an outsider runs on a file they did not create. A hostile or truncated file must produce a typed refusal, never an unbounded read or a partial parse; and the two independent implementations must agree on the CLI contract or "independent verification" means two different answers. The bounded read is deliberately scoped to the caller-chosen input edge — not to a hypothetical automatic service — so it is a hardening of a shipped surface, not a new product bet.
- **Fully verifiable on this Linux host.** Rust unit + real-binary integration tests, Node `node:test`, a cross-language CLI matrix gate, and the existing receipts whole-branch gate. No installed device, Windows host, hosted tenant, canary or browser is needed; all such cases stay `unexecuted`.
- **Why it beats the alternatives.** The other named residuals are either operator-gated (`RUNS-CLOSURE.md:68-72,84-86`: canary/Task 8, hosted rollout, device acceptance), already carried by an in-flight plan (dedupe/restart → Restart-safe; journal rows → Honest Journal; client-facing copy → Console Run Recovery), explicitly ruled non-blocking with no code change requested (`PANEL-STAGE4-CLOSURE.md:35,58`: Unicode `Cf` path hardening is cosmetic/spoofing-only, "record in a later closeout sweep"), or two-line cleanups (`RUNS-CLOSURE.md:77-78`: verb-order assertion, legacy wrapper). Hosted multi-tenant isolation is out of scope (`PRODUCT.md:25-27`, `CONSOLE-TRUST-CLOSURE.md:5-9`); merge/push/deploy/canary are OPERATOR-GATED (`docs/superpowers/reviews/2026-12-02-integration-readiness.md:7-9,168`) and appear nowhere in this plan. The eight approved-but-unpushed branches are not integrated here.

## Dependency and execution precondition

Written against **`feat/verifiable-receipts` tip `809f16fa`** (Receipts T7: gate committed and independently reviewed APPROVED with only Informationals; `git status` clean at that worktree). Create a fresh worktree `.superpowers/worktrees/receipt-input-hardening`, branch `feat/receipt-input-hardening`, with `superpowers:using-git-worktrees` before Task 1. If Receipts T8 has landed by execution time, rebase onto its new tip: T8 is a documentation/gate note, so **no text conflict is expected** in any file this plan edits. Do not touch `.superpowers/worktrees/verifiable-receipts`, `restart-safe-runs`, `honest-journal-rows`, `console-run-recovery`, `recoverable-runs`, `panel-*`, `helper-*`, `kiln-*`, or the dirty main worktree. **Do not merge, push, deploy, touch a device, or perform canary/Task 8 steps in this workstream.**

Shared host discipline: before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; `export PATH=/home/zss/.cargo/bin:$PATH`; `--offline -j 2`; never `--release`; run cargo with `--manifest-path device/Cargo.toml` from the worktree root; run Node with `--test-concurrency=1`. No command output, file content, key, seed, token, path, command body or receipt byte becomes an evidence file. Every Windows-native/installed-device/console-UI/hosted/canary/merge-push-deploy case is recorded `unexecuted`, never green. Write scopes are single-owner per commit: `summrise-receipt.rs` T1 → T2 (one writer, in order); `receipt_cli.rs` T2 → T5 (one writer, in order); `verify-receipt.mjs` T3; both CLIs' test files T4 → T6 (one writer per file, in order); parity gate `scripts/check-receipt-parity*` T7; review note T8.

## Global Constraints

- `RECEIPT_READ_BYTES = 1_048_576` (1 MiB) in **both** languages. The cap is applied as `limit + 1` bytes read so "exactly at the cap" is accepted and "one byte over" is refused; no silent truncation, no partial JSON parse.
- Rust: `pub(crate) const RECEIPT_READ_BYTES: u64` and `fn read_capped(path: &Path) -> Result<String, VerifyError>` live in `device/device/src/bin/summrise-receipt.rs` beside `verify_receipt` (`:457`). Over-cap, unreadable and invalid-UTF-8 files all map to `VerifyError::Io(&'static str)` — `exit 2` via the existing `verify_exit_code` (`:526-531`). Two new fixed sentences are added: `VERIFY_READ_IO` (same wording as Node's `NEXT_ACTION.io`) and `VERIFY_TOO_LARGE`.
- Node: `const RECEIPT_READ_BYTES = 1024 * 1024`, `function readCapped(path)` in `scripts/verify-receipt.mjs` beside `main`; strict UTF-8 via `new TextDecoder('utf-8', { fatal: true })` so replacement characters never reach `verifyEnvelope`. Over-cap returns `emit('receipt-too-large', process.stderr, 2)` with a new `NEXT_ACTION` entry; I/O keeps `emit('io', ..., 2)`.
- Refusal text is closed and path-free: never a file path, a raw byte, a command, an argument, a digest, a seed, or an output body. `NEXT_ACTION` existing sentences at `:43-54` are not reworded; only the one new key is added.
- Exit contract (both CLIs): verified (including an honest `unknown`) `0`; refused `1`; usage/I/O/over-cap `2`. Bare invocation, `--help`/`-h`/`help`, unknown verb and missing flags all go to **stderr** with exit `2`. The two CLIs' usage *text* may differ (each names its own invocation); their exit code, output stream and "no verdict fields on stdout" behavior must match.
- Identity-key refusals stay as they are in production (`read_identity` at `:110-141`: missing / not regular / not 32-byte hex / not mode `0600` → `IssueError::Identity` → exit `1`). This workstream adds **black-box proof only**; it does not soften the mode check, mint a key, or echo a seed.
- The committed fixture `scripts/fixtures/receipt-v1.json`, wire v1 domain `summrise-receipt-v1`, canonical byte order, output-scope vocabulary, state vocabulary and `authorization: "not-recorded-v1; see the audit"` are byte-identical before and after. An honest `unknown` still verifies with exit `0` and never renders success.
- No new dependency, no `Cargo.toml`/`Cargo.lock` change, no MCP tool/registry/schema/catalogue/console/panel/device-runtime change, no new persisted artifact other than the review note, no push/merge/deploy/canary/device step.

## Review Focus

These are the inputs the shipped happy path does not exercise. Each line is pinned by a named test in the owning task.

- A receipt file one byte over 1 MiB, exactly at 1 MiB, or containing invalid UTF-8 → typed refusal with exit `2`, no verdict, no path or bytes in the message → T1 `a_capped_read_refuses_one_byte_over`, `a_capped_read_accepts_exactly_the_cap`, `a_capped_read_refuses_invalid_utf8_without_bytes`; T2 `an_oversized_receipt_exits_2_without_a_verdict`; T3 `an_oversized_receipt_exits_2_without_a_verdict_in_node`.
- Bare invocation, `--help` and an unknown verb → exit `2` on stderr in **both** languages, never a stdout verdict or exit `0` → T4 `a_bare_rust_invocation_exits_2`, `a_rust_help_invocation_exits_2`, `a_bare_node_invocation_exits_2`, `a_node_help_invocation_exits_2`.
- A missing or world-readable `identity.key` → real-binary refusal by fixed sentence, no key minted, no seed echoed → T5 `a_missing_identity_key_is_refused_by_the_cli`, `a_world_readable_identity_key_is_refused_by_the_cli`.
- Hardening must not change honest verdicts: the committed signed fixture and a signed `unknown` still verify with exit `0`, identical field names, no success wording for `unknown` → T6 `the_committed_fixture_still_verifies_in_rust`, `the_committed_fixture_still_verifies_in_node`, `an_unknown_receipt_still_exits_0_in_rust`, `an_unknown_receipt_still_exits_0_in_node`.
- The two implementations drift (different cap, different exit, a verdict on stdout for a refusal) → the cross-language matrix gate fails with the exact case named → T7 `a_matrix_case_pins_every_exit_code_and_stream`, whole-branch gate in T8.

---

## File Structure

| File | Responsibility |
|---|---|
| `device/device/src/bin/summrise-receipt.rs` (modify) | `RECEIPT_READ_BYTES`, `read_capped`, two fixed I/O sentences, `verify_receipt` wiring, bare/help → `exit 2` on stderr. |
| `device/device/tests/receipt_cli.rs` (modify) | Real-binary tests: oversized refusal, bare/help exit parity, black-box identity-key refusals, honest fixture/unknown regression. |
| `scripts/verify-receipt.mjs` (modify) | Independent Node `RECEIPT_READ_BYTES`, `readCapped`, strict UTF-8, `receipt-too-large` refusal, help → exit 2. |
| `scripts/verify-receipt.test.mjs` (modify) | Node tests mirroring the Rust real-binary assertions. |
| `scripts/check-receipt-parity.mjs` (new, T7) | Cross-language CLI matrix gate: runs both verifiers over the same cases, asserts exit/stream/no-leak parity. |
| `scripts/check-receipt-parity.test.mjs` (new, T7) | Pins the matrix, the exit map and the no-leak assertion logic without invoking a browser. |
| `docs/superpowers/reviews/2026-12-09-receipt-input-hardening.md` (new, T8) | Review Focus verdicts, exact gate commands/counts, T8 obligations closed, `unexecuted` list, carry-forward. |

---

### Task 1: Pure bounded UTF-8 reader in the Rust verifier

**Files:**
- Modify: `device/device/src/bin/summrise-receipt.rs:32-43` (new constants) and beside `verify_receipt` at `:454-471` (`read_capped`)
- Test: inline `#[cfg(test)] mod tests` in the same binary file (existing tests begin near `:690`)

**Interfaces:**
- Consumes: `VerifyError::Io(&'static str)` (`:372-381`); `File` and `Read` are already imported at `:10-11`; no new import or crate.
- Produces: `pub(crate) const RECEIPT_READ_BYTES: u64 = 1_048_576`; `const VERIFY_READ_IO: &str = "Check the receipt file path and try again."`; `const VERIFY_TOO_LARGE: &str = "The receipt file is too large; re-export a single v1 receipt."`; `fn read_capped(path: &Path) -> Result<String, VerifyError>`. `read_capped` opens with `File::open`, reads `take(RECEIPT_READ_BYTES + 1)` into a `String`, returns `VerifyError::Io(VERIFY_READ_IO)` for open/read/invalid-UTF-8 failure and `VerifyError::Io(VERIFY_TOO_LARGE)` when the `(cap + 1)`-th byte was present. Never formats the path or any byte into the error.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_capped_read_accepts_exactly_the_cap() {
    // write RECEIPT_READ_BYTES bytes of valid ASCII to a temp file
    assert!(read_capped(&path).is_ok());
}

#[test]
fn a_capped_read_refuses_one_byte_over() {
    // write RECEIPT_READ_BYTES + 1 bytes
    assert_eq!(read_capped(&path), Err(VerifyError::Io(VERIFY_TOO_LARGE)));
}

#[test]
fn a_capped_read_refuses_invalid_utf8_without_bytes() {
    // write [0xff, 0xfe] to a temp file
    let err = read_capped(&path).unwrap_err();
    assert_eq!(err, VerifyError::Io(VERIFY_READ_IO));
    assert!(!format!("{err}").contains("0xff"));
}

#[test]
fn a_missing_file_is_refused_by_name() {
    let err = read_capped(&Path::new("<tmp>/absent")).unwrap_err();
    assert_eq!(err, VerifyError::Io(VERIFY_READ_IO));
}
```

Use the same temp-file pattern already used by the binary's inline tests (unique path from pid + atomic counter, removed at the end); no fixture outside this task.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `export PATH=/home/zss/.cargo/bin:$PATH; [ "$(ps -eo comm | grep -cE '^(cargo|rustc)$')" = 0 ]; cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-receipt --offline -j 2 read_capped`
Expected: FAIL — unresolved `read_capped`, `RECEIPT_READ_BYTES`, `VERIFY_TOO_LARGE`.

- [ ] **Step 3: Implement `read_capped` in `device/device/src/bin/summrise-receipt.rs`**

`File::open(path)?.take(RECEIPT_READ_BYTES + 1).read_to_string(&mut text)?`; if `text.len() as u64 > RECEIPT_READ_BYTES` return the over-cap error. Map every `io::Error` to `VERIFY_READ_IO` with `map_err(|_| ...)`, never `?` on a formatted error. Add the two constants beside `HISTORY_READ_BYTES`/`VERIFY_CHECK_KEY`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-receipt --offline -j 2 read_capped`
Expected: PASS — 4/4 named tests.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/bin/summrise-receipt.rs
git commit -m "feat(receipt): bound the offline verifier's receipt read"
```

---

### Task 2: Wire the bounded read into `verify_receipt` and prove it at the real binary

**Files:**
- Modify: `device/device/src/bin/summrise-receipt.rs:457-461`
- Modify: `device/device/tests/receipt_cli.rs` (add one named test beside the existing `verify` tests)

**Interfaces:**
- Consumes: `read_capped`, `VERIFY_TOO_LARGE` from Task 1; `Fixture::new`, `Fixture::run`, `Fixture::write_key`, `Fixture::issue_to` from `receipt_cli.rs:24-85`.
- Produces: `verify_receipt` returns the same `(ReceiptVerdict, ReceiptEnvelope)` on success; over-cap input is now a typed `VerifyError::Io` → exit `2`. No new symbol used by later tasks.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn an_oversized_receipt_exits_2_without_a_verdict() {
    // Fixture::new("oversize"); write_key(); issue_to("run-1", &good_path)
    // read the good receipt, append 1_048_576 spaces to a new path
    let out = fixture.run(&["verify", "--receipt", oversized.to_str().unwrap(),
                            "--device", &device_id]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("too large"));
    assert!(!err.contains(oversized.to_str().unwrap()));
    assert!(!err.contains("srm_secret")); // the fixture command carries a credential shape
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2 an_oversized_receipt_exits_2_without_a_verdict`
Expected: FAIL — status `0` and a parsed-verdict stdout, because `fs::read_to_string` still accepts the file.

- [ ] **Step 3: Replace the unbounded read**

Change `verify_receipt` at `:458-459` from `fs::read_to_string(&args.receipt).map_err(...)` to `read_capped(&args.receipt)?`. Leave the `serde_json::from_str` arm, key decode and `core_verify` mapping byte-identical.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2` then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-receipt --offline -j 2`
Expected: both PASS; no existing test count drops.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/bin/summrise-receipt.rs device/device/tests/receipt_cli.rs
git commit -m "fix(receipt): refuse an oversized receipt before parsing it"
```

---

### Task 3: Independent bounded read in the Node verifier

**Files:**
- Modify: `scripts/verify-receipt.mjs:12-14` (imports), `:43-54` (`NEXT_ACTION`), beside `:380-385` (`readCapped` / `main`)
- Modify: `scripts/verify-receipt.test.mjs` (three named tests beside `runCli` tests)

**Interfaces:**
- Consumes: `NEXT_ACTION`, `emit`, `CLI`, `signedEnvelope`, `runCli` from the existing files; no Rust code, no Rust binary.
- Produces: `const RECEIPT_READ_BYTES = 1024 * 1024`; `function readCapped(path)` returning either the decoded `string` or `null` after emitting the correct refusal; new key `receipt-too-large` in `NEXT_ACTION`. Later tasks only rely on the exit codes and the "no stdout verdict on refusal" invariant.

- [ ] **Step 1: Write the failing tests**

```js
test('an_oversized_receipt_exits_2_without_a_verdict_in_node', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'verify-receipt-cap-'));
  const p = path.join(dir, 'receipt.json');
  writeFileSync(p, JSON.stringify(signedEnvelope()) + ' '.repeat(1024 * 1024), 'utf8');
  const r = spawnSync(process.execPath, [CLI, 'verify', '--receipt', p, '--device', DEVICE_ID], { encoding: 'utf8' });
  assert.equal(r.status, 2);
  assert.equal(r.stdout, '');
  assert.match(r.stderr, /too large/);
  assert.ok(!r.stderr.includes(p));
});

test('a_capped_receipt_still_verifies_in_node', () => { /* signedEnvelope() written normally; status 0 */ });
test('an_invalid_utf8_receipt_is_refused_without_bytes_in_node', () => { /* write [0xff,0xfe]; status 2; no byte in stderr */ });
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs -t "oversized|invalid_utf8"`
Expected: FAIL — oversized input currently verifies (status `0`), invalid UTF-8 becomes replacement characters or a malformed-envelope refusal with the wrong sentence.

- [ ] **Step 3: Implement `readCapped` and wire `main`**

Import `openSync`/`readSync`/`closeSync` from `node:fs`. `readCapped` opens the path, reads at most `RECEIPT_READ_BYTES + 1` bytes into one buffer, closes the fd in both paths, decodes with `new TextDecoder('utf-8', { fatal: true })`, and on over-cap or decode/IO error emits `receipt-too-large` / `io` on stderr with code `2`, returning `null`. Replace the `readFileSync` block at `:380-385` with `const raw = readCapped(options.receipt); if (raw === null) return 2;`. Keep `verifyEnvelope` and the verdict-field output byte-identical.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs`
Expected: PASS — all existing tests plus the three new ones; count does not drop.

- [ ] **Step 5: Commit**

```bash
git add scripts/verify-receipt.mjs scripts/verify-receipt.test.mjs
git commit -m "fix(receipt): bound the Node verifier's receipt read"
```

---

### Task 4: One usage exit contract in both CLIs

**Files:**
- Modify: `device/device/src/bin/summrise-receipt.rs:533-538` (`main`)
- Modify: `device/device/tests/receipt_cli.rs` (two named tests)
- Modify: `scripts/verify-receipt.mjs:363-368` (`main`)
- Modify: `scripts/verify-receipt.test.mjs` (two named tests)

**Interfaces:**
- Consumes: `USAGE` (Rust `:36`), `verify_exit_code` (Rust `:526-531`), Node `USAGE` (`:356`) and `emit` (`:358`).
- Produces: bare invocation, `--help`, `-h` and `help` all exit `2` and write usage to stderr in both languages; no stdout verdict. Single-writer rule: this is the only task that touches both CLIs' `main`, so it runs after Tasks 2 and 3 and before Task 6.

- [ ] **Step 1: Write the failing tests**

Rust (in `receipt_cli.rs`, using `Fixture::new(...).run(&[...])`):
```rust
#[test] fn a_bare_rust_invocation_exits_2() { /* run(&[]); status Some(2); stdout empty; stderr contains "usage:" */ }
#[test] fn a_rust_help_invocation_exits_2() { /* run(&["--help"]); same assertions */ }
```
Node (in `verify-receipt.test.mjs`):
```js
test('a_bare_node_invocation_exits_2', () => {
  const r = spawnSync(process.execPath, [CLI], { encoding: 'utf8' });
  assert.equal(r.status, 2); assert.equal(r.stdout, ''); assert.match(r.stderr, /Usage:/);
});
test('a_node_help_invocation_exits_2', () => { /* ['--help']; same assertions */ });
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2 rust_invocation_exits_2` and `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs -t "node_invocation_exits_2"`
Expected: FAIL — Rust tests see status `0` and usage on stdout; Node help test sees status `0` and usage on stdout.

- [ ] **Step 3: Change both `main` arms together**

Rust `:535-538`: replace `println!("{USAGE}"); return;` with `eprintln!("{USAGE}"); std::process::exit(verify_exit_code(&VerifyError::Usage(USAGE)));`. Node `:364-367`: replace `process.stdout.write(\`${USAGE}\n\`); return 0;` with `return emit('usage', process.stderr, 2);`. Neither usage string is reworded.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2` and `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs`
Expected: both PASS; all four named tests green; no existing assertion weakened.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/bin/summrise-receipt.rs device/device/tests/receipt_cli.rs scripts/verify-receipt.mjs scripts/verify-receipt.test.mjs
git commit -m "fix(receipt): make usage exit 2 in both offline verifiers"
```

---

### Task 5: Black-box identity-key refusal proof

**Files:**
- Modify: `device/device/tests/receipt_cli.rs` (two named tests beside the Task 2 test)

**Interfaces:**
- Consumes: `Fixture::new`, `Fixture::run`, `Fixture::write_row`, `Fixture::write_key` (`:49-61`), `IssueError::Identity` → exit `1` via `exit_code` (`:518-524`); production `read_identity` at `:110-141` is **not** modified.
- Produces: no new production symbol; a test-only proof that the CLI refuses before minting a key. This is the named T8 obligation at `review-receipts-t7.md:64`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
#[cfg(unix)]
fn a_missing_identity_key_is_refused_by_the_cli() {
    // Fixture::new("no-key"); write_row("run-1", "echo Bearer srm_secret", Some(0), false)
    let before = fs::read_dir(&fixture.data).count();
    let out = fixture.run(&["issue", "--data", fixture.data.to_str().unwrap(), "--id", "run-1"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("identity.key is missing"));
    assert!(out.stdout.is_empty());
    assert_eq!(fs::read_dir(&fixture.data).count(), before, "no key was minted");
}

#[test]
#[cfg(unix)]
fn a_world_readable_identity_key_is_refused_by_the_cli() {
    // write_key(), then chmod 0644
    let out = fixture.run(&["issue", ...]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr.contains("identity.key must be mode 0600"));
    assert!(!stderr.contains("<seed>")); // no hex seed, path or command in the message
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2 identity_key_is_refused_by_the_cli`
Expected: FAIL — the named tests do not exist yet (compilation reports no such tests); this establishes the gap honestly rather than pretending RED was observed on production behavior.

- [ ] **Step 3: Add the two black-box assertions**

Implement exactly the two tests above; reuse the fixture helpers, do not add a new crate or a mock. If the real binary's message differs from the assumed static text, pin the **actual** static text from `read_identity` (`:114`, `:139`) and keep the assertion on that exact sentence.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2`
Expected: PASS — both new tests plus all prior real-binary tests.

- [ ] **Step 5: Commit**

```bash
git add device/device/tests/receipt_cli.rs
git commit -m "test(receipt): prove key refusal through the real CLI"
```

---

### Task 6: Honest verdicts survive hardening (both languages)

**Files:**
- Modify: `device/device/tests/receipt_cli.rs` (two named tests)
- Modify: `scripts/verify-receipt.test.mjs` (two named tests)

**Interfaces:**
- Consumes: `scripts/fixtures/receipt-v1.json` (the committed cross-language envelope), `signedEnvelope()` (Node test `:54-61`), `Fixture::issue_to` and the device id from `Fixture::write_key` (Rust).
- Produces: no production symbol; a regression gate that the cap/exit work of Tasks 1–4 did not change the honest success, honest `unknown`, field names or no-leak behavior.

- [ ] **Step 1: Write the failing tests**

Rust: `the_committed_fixture_still_verifies_in_rust` — read `<worktree>/scripts/fixtures/receipt-v1.json` via `Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fixtures/receipt-v1.json")`, run the real binary `verify --receipt <fixture> --device <fixture device id>` (the fixture's device id is the public half of `[0x5a; 32]`, already computed by `Fixture::write_key`), assert status `0`, stdout has the six field names in order and no `facts.command` text. Rust also gets `an_unknown_receipt_still_exits_0_in_rust`: issue a row with `exit_code: null, timed_out: false`, verify its receipt, assert status `0` and the existing unknown sentence with no success wording.
Node: `the_committed_fixture_still_verifies_in_node` runs the Node CLI against the same committed fixture; `an_unknown_receipt_still_exits_0_in_node` uses `signedEnvelope({ exit_code: null, timed_out: false })` (the closed `unknown` shape at `verify-receipt.mjs:146,336`), asserts status `0`, verdict contains the existing `UNKNOWN_SENTENCE`, and no "succeeded"/"completed"/`0` exit line. No cross-spawning between the two test files.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2 still_verifies` and `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs -t "still_exits_0"`
Expected: FAIL — the named regression tests are absent before this task.

- [ ] **Step 3: Add the four regression assertions**

Implement the tests above with no production edit. Pin the exact field names from Rust `render_text` (`:493-502`) and Node `main` (`:390-398`): `state`, `signature`, `device_id`, `run_id`, `output_integrity`, `authorization`. Assert no command, argument, digest or output body appears on stdout.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2` and `node --test --test-concurrency=1 scripts/verify-receipt.test.mjs`
Expected: PASS; honest `unknown` remains exit `0` with `UNKNOWN_SENTENCE` and no success wording.

- [ ] **Step 5: Commit**

```bash
git add device/device/tests/receipt_cli.rs scripts/verify-receipt.test.mjs
git commit -m "test(receipt): pin honest verdicts after the input hardening"
```

---

### Task 7: Cross-language CLI matrix gate

**Files:**
- Create: `scripts/check-receipt-parity.mjs`
- Create: `scripts/check-receipt-parity.test.mjs`

**Interfaces:**
- Consumes: the two CLIs by path — Node CLI as `scripts/verify-receipt.mjs`, Rust CLI as a required `--receipt-bin <path>` argument (the gate does not guess a `target/debug` path); `scripts/fixtures/receipt-v1.json`; `DEVICE_ID` derivation already used in `verify-receipt.test.mjs:21-30`.
- Produces: `main(argv)` with `--receipt-bin`, `--node-cli` and `--fixture` options and a `--self-test` mode; a fixed matrix of cases `{name, argv, expected_exit, expected_stream, forbidden_stdout}`. Exit `0` when every case agrees across both languages, `1` on any mismatch, `2` on bad usage. No file is written by the gate.

- [ ] **Step 1: Write the failing tests**

`scripts/check-receipt-parity.test.mjs` asserts: the matrix contains at least the cases `bare`, `help`, `unknown-verb`, `missing-file`, `oversized`, `valid-fixture`, `tampered-fixture`; every case declares `expected_exit` and `expected_stream`; refusal cases declare `forbidden_stdout` including `state:` and `signature: valid`; `main(["--self-test"])` exits `0` for the matrix itself. No Chromium, no cargo.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `node --test --test-concurrency=1 scripts/check-receipt-parity.test.mjs`
Expected: FAIL — module absent.

- [ ] **Step 3: Implement the gate**

`check-receipt-parity.mjs` exports `MATRIX` and `main`; for each case it spawns both CLIs with `spawnSync`, compares actual exit code to `expected_exit`, asserts the message stream is the declared one, and asserts refusal stdout never contains verdict fields. `oversized` is built in a temp dir with `RECEIPT_READ_BYTES + 1` bytes; `tampered-fixture` flips one byte of the fixed fixture; all temp dirs are removed. Refusal text is compared only for "names a next action and contains no path/secret", not for byte equality across languages.

- [ ] **Step 4: Run the tests and the gate to verify they pass**

Run: `node --test --test-concurrency=1 scripts/check-receipt-parity.test.mjs` then build the binary once (`cargo build --manifest-path device/Cargo.toml -p summrise-device --bin summrise-receipt --offline -j 2`) and run `node scripts/check-receipt-parity.mjs --receipt-bin <worktree>/target/debug/summrise-receipt --node-cli scripts/verify-receipt.mjs --fixture scripts/fixtures/receipt-v1.json`
Expected: tests PASS; gate prints each case with both exit codes and exits `0`.

- [ ] **Step 5: Commit**

```bash
git add scripts/check-receipt-parity.mjs scripts/check-receipt-parity.test.mjs
git commit -m "test(receipt): add a cross-language verifier exit gate"
```

---

### Task 8: Whole-branch gate and review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-09-receipt-input-hardening.md`
- Test: the note itself plus the gate commands below

**Interfaces:**
- Consumes: all seven prior tasks; no new production symbol.
- Produces: a review note with the five Review Focus verdicts and named tests, exact commands/exit codes/counts, the five T7 obligations marked closed or explicitly still deferred, the untouched `unexecuted` list, and carry-forward.

- [ ] **Step 1: Write the failing check — the note does not exist**

Run: `test -f docs/superpowers/reviews/2026-12-09-receipt-input-hardening.md`
Expected: FAIL.

- [ ] **Step 2: Run the whole-branch gate**

```bash
export PATH=/home/zss/.cargo/bin:$PATH
cd <worktree-root>
[ "$(ps -eo comm | grep -cE '^(cargo|rustc)$')" = 0 ]
cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-receipt --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_cli --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_wire --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-device --test receipt_honesty --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2
cargo fmt --manifest-path device/Cargo.toml -p summrise-core -p summrise-device -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets --offline -j 2 -- -D warnings
node --test --test-concurrency=1 scripts/verify-receipt.test.mjs
node --test --test-concurrency=1 scripts/check-receipt-parity.test.mjs
node scripts/check-receipt-parity.mjs --receipt-bin <worktree>/target/debug/summrise-receipt --node-cli scripts/verify-receipt.mjs --fixture scripts/fixtures/receipt-v1.json
node scripts/check-architecture.mjs
git diff --name-only 809f16fa...HEAD -- device/Cargo.lock   # expected: empty
```

Expected: every command exit `0`; `Cargo.lock` diff empty; no evidence payload, key, path or receipt byte written into the tree.

- [ ] **Step 3: Write the review note**

Record: each gate's actual exit code and test counts; the five Review Focus rows with test names; and the disposition of `review-receipts-t7.md:60-65` obligations — command-on-wire scope stated (`:60`), bounded read closed (`:61`), Rust/Node exit parity closed (`:62`), unexecuted list unchanged (`:63`), black-box key refusal closed (`:64`), signature provenance-only wording repeated (`:65`). Repeat plainly that a verified signature proves key provenance and record integrity only, not command correctness, machine integrity or output completeness. Keep the explicit `unexecuted` list: Windows-native identity DACL enforcement, installed-device acceptance, console/UI integration, canary/Task 8, hosted service, and every merge/push/deploy.

- [ ] **Step 4: Verify the note**

Run: `test -f docs/superpowers/reviews/2026-12-09-receipt-input-hardening.md && grep -c 'unexecuted' docs/superpowers/reviews/2026-12-09-receipt-input-hardening.md`
Expected: exit `0` and a positive count.

- [ ] **Step 5: Commit**

```bash
git add docs/superpowers/reviews/2026-12-09-receipt-input-hardening.md
git commit -m "docs(receipt): record the verifier hardening gate and closed obligations"
```

---

## Task Ordering and Dependencies

| Lane | Tasks | Rule |
|---|---|---|
| Rust binary | T1 → T2 → T4 (Rust half) | One writer for `summrise-receipt.rs`; `verify_receipt` needs `read_capped`; `main` change is last. |
| Rust real-binary tests | T2 → T5 → T4 (Rust tests) → T6 (Rust tests) | One writer for `receipt_cli.rs`, strictly in order. |
| Node | T3 → T4 (Node half) → T6 (Node tests) | One writer per Node file; shares the cap and exit values pinned in Global Constraints, so T3 can run while T1/T2 run. |
| Gate + note | T7 (after T4 + T6) → T8 (after T7) | T7 needs both built CLIs; T8 needs every gate green. |

**Exact first task: T1** — the pure `read_capped` primitive and its four inline tests. T1 must land alone. Once T1 lands, T3 starts in the Node lane (disjoint files), T2 follows in the Rust lane, and T5 follows T2 on the Rust test file. T4 joins only after both readers are in; T6 after T4; T7 after T6; T8 last. Each commit is independently reviewable: a reviewer can reject the Node decode semantics without affecting the Rust CLI, and vice versa. No task merges, pushes, deploys, or touches a device.

## Known Risks

1. **Cross-language drift (highest).** A different cap, a different UTF-8 failure mode, or a refusals-on-stdout mismatch would make the "independent verifier" give two answers. Mitigation: one 1 MiB constant copied verbatim into Global Constraints and both implementations; strict `TextDecoder` in Node vs `read_to_string` in Rust; T7's matrix gate fails by named case; T8 re-runs it.
2. **A refusal leaks input or a hardening change rewrites an honest verdict.** A path in an error, a raw byte from invalid UTF-8, or an `unknown` suddenly rendered as success would be a product-level defect even with a correct cap. Mitigation: `&'static str`/`NEXT_ACTION` messages only, explicit no-byte assertions in T1/T2/T3, and T6's fixture/unknown regression in both languages.
3. **In-flight base movement and hidden callers of the old exit code.** Receipts T8 may land after this branch is cut; and a script/test somewhere may still expect `--help` to exit `0`. Mitigation: rebase on T8 (docs-only, no expected conflict), grep for `--help`/bare-invocation assertions during T4, and let the T8 whole-branch gate plus `check-architecture.mjs` catch any missed caller. No operator-gated step is introduced to "fix" a failing gate.

Additional scope risks: (a) the bounded read is deliberately at the caller-chosen file edge; a future automatic receipt service would need its own bounds and a fresh review, and the note says so rather than claiming this closes that hypothetical; (b) the `cf` Unicode path hardening from `PANEL-STAGE4-CLOSURE.md:58` and the verb-order assertion from `RUNS-CLOSURE.md:77` remain explicitly out of scope — they are different surfaces and must not be smuggled into this branch; (c) Windows DACL, installed-device proof, console UI, hosted, canary and all merge/push/deploy remain `unexecuted`, never green.

## Self-review

- **Spec coverage:** every code-shaped obligation in `review-receipts-t7.md:60-65` maps to a task (`:60` → T8 note; `:61` → T1–T3; `:62` → T4; `:63` → T8 note; `:64` → T5; `:65` → T8 note); the plan's own exit-code constraint (`:43`) maps to T4. The `unexecuted` list is preserved, not planned as agent work.
- **Step scan:** each step writes one test, one signature/value, one command, or one commit; there is no "handle edge cases" line and no function body supplied where a signature and test already determine it.
- **Type consistency:** `read_capped`, `RECEIPT_READ_BYTES`, `VerifyError::Io`, `NEXT_ACTION`, `USAGE`, `verify_exit_code`, `Fixture::run`, `signedEnvelope`, `runCli` and the six verdict field names are used identically in every task.
- **Review Focus:** all five input classes above are pinned by named tests in T1–T7.
- **Proportion:** the plan decides files, names, constants, exit codes and commands; it leaves the bodies of `read_capped`, `readCapped` and the gate to the implementer.
