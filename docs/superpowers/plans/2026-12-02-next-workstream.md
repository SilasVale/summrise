> STATUS (2026-12-02): code-complete + APPROVED at ca2e75a6; gate PASS; unpushed/unmerged.

# Kiln V1.1 — Honest Envelopes and At-Rest Secret Hygiene Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the actionable residual debt left by the APPROVED Kiln Compile Plugin V1 branch — cases where a caller is told "success" for an unknown result, where a wrong-target response cannot be detected, where configured secrets reach the raw `build.log` on disk, and where the manifest's SHA is never checked against the bytes it describes — without reopening residuals that already carry an explicit ruling.

**Architecture:** One crate (`summrise-kiln`) and its CLI/MCP boundary, changed additively behind the existing closed `kind`/`code` vocabulary (`device/kiln/src/envelope.rs`). Tasks 1–4 tighten the MCP boundary and the log writer; Tasks 5–6 close the artifact and supervisor-kill gaps; Task 7 proves the pure logic still compiles and behaves on a Windows target; Task 8 is the whole-branch gate and review note. Every task has its own RED→GREEN evidence and commit, so a reviewer can reject one without disturbing its neighbours. The canary (V1 Task 8) stays NO-GO — this plan is code only.

**Tech Stack:** Rust 2021 (`summrise-kiln`, `summrise-plugin-sdk`, `summrise-plugin-host`), existing `libc`/`sha2`/`serde_json` dependencies only, `tokio::test` with a fake Unix-socket capability broker in `device/kiln/tests/plugin.rs`, real-binary contract tests in `device/kiln/tests/contract.rs`, `cargo xwin check` cross-build.

**Spec:**
- `docs/PRODUCT.md:61-65` — pillar 3 "Record and brake": a token names its tools, the record shows every call, and handing over stays reversible; `:107-133` design rules 7 ("an error names the next action") and 10 ("every addition names what it replaces").
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:45-52,58-66` — priority #1 is safety/isolation/authorization/data boundary; hard constraints forbid reporting `unknown` as success, leaking secrets, deploying, merging and pushing.
- Working-tree evidence `.superpowers/worktrees/device-panel-ai-workspace/.superpowers/sdd/2026-11-30-kiln-compile-plugin-v1/V1-CLOSURE-SUMMARY.md:3-7,47-57` (APPROVED at `f9864c14`; canary parked; residuals table) and `final-review-2.md:78-92` (the exact twelve residuals with rulings and cost-if-wrong).
- Backing evidence for each fix: `harden-logs-review.md` (at-rest log), `store-adversary-v2.md` §4 (single-process store), `supervisor-gate-review.md` Minor 1 (B2 kill test debt), `artifacts-fix-review.md` (symlink TOCTOU), `security-audit-v2.md` M1/M3/M5/M6 (unknown-as-success, digest-vs-bytes, redaction, identifier binding).

## Workstream choice and evidence

**Picked: Kiln V1.1, the first follow-up to the only major closeout whose residuals are still technically actionable in this checkout.** Ranks in the scout (`next-workstream-scout.md:264-280`) are all in flight or gated: Panel Stage 3 is `.superpowers/worktrees/panel-stage3` (APPROVED, `PANEL-STAGE3-CLOSURE.md`), helper H1 is `.superpowers/worktrees/helper-integration` (code APPROVED, Task 8 operator-gated — `HELPER-H1-CLOSURE.md:3,51-58`), and local workspace trust is `feat/console-trust` (T1–T4 approved, T5 in flight). QW1 is a one-commit S task with the fix already sitting in `fix/qw1-launch`; QW2 is a ledger ruling with no code. This workstream is the only remaining one that (a) is named by a recent final review rather than invented here, (b) is fully testable on this Linux host with Rust and real binaries, and (c) is disjoint from every in-flight worktree.

- **User value now.** Three residuals are live honesty/security defects, not tidy-ups: `job.status`/`job.cancel` answer `ok:true` for `state:"unknown"` (`device/kiln/src/plugin.rs:481,752-773`) — directly against the loop's "unknown never success" rule; `job.logs` and `preflight` carry no wire identifier their response can echo (`plugin.rs:265-335`, `envelope.rs`), so a wrong-target reply is undetectable; and `LogCap::append_line` applies only pattern redaction, not the configured value-aware layer (`logs.rs:337-352` vs `logs.rs:74-125`), so a short configured secret can land in the raw owner-owned `build.log`. The artifact read-back checks manifest shape but never re-hashes the copied bytes (`artifacts.rs:161-219`), so a swapped file with a well-formed manifest is published as verified.
- **Risk.** Lower than any in-flight workstream: one crate, no new dependency, no doctor/patient product surface, no identity change, no device. The main risk is wire-shape drift in Task 2; V1 is explicitly not deployed (`envelope.rs:1-5`), so one additive `request_id` echo can be changed on both sides in the same commit and pinned by the real-binary contract in Task 8.
- **Effort.** **M** (eight small slices, each one module/test file, S–M). Every task owns a distinct file set except `plugin.rs` (Tasks 1, 2, 4 — sequential, one writer) and `tests/build.rs` (Tasks 3, 6 — sequential).
- **Deliberately NOT reopened** (rule 10: the default answer to "and also" is no; each already has a ruling and cost-if-wrong in `final-review-2.md:83-92`): single-process `JobStore` cross-process races (out of V1 scope; production opens one store per process), retention/storage-cap/global concurrency (docs-only, PARKED in `canary-checklist.md:78-82`), `DeviceConfig` enforcement (docs-only), `tests/contract.rs` being `#![cfg(unix)]` as a *deployment* claim (Task 7 adds Windows-target coverage of the pure logic but does not claim a Windows host), and canary Task 8 (four operator confirmations still unchecked). Task 5 closes the *cost-if-wrong* of the parked symlink TOCTOU by re-hashing entries — it does not reopen the ruling.

## Dependency and execution precondition

Written against `feat/kiln-compile-plugin` @ TRUE FINAL HEAD `f9864c14` (base main `8a6092cf`), in worktree `/home/zss/summrise-product/.superpowers/worktrees/device-panel-ai-workspace`. Create a **fresh worktree** from that branch with `superpowers:using-git-worktrees` before Task 1. Do not touch `.superpowers/worktrees/panel-stage3`, any `helper-*`, `console-trust`, `fix/qw1-launch`, or the dirty main worktree (round-27 helper + QW1 WIP must stay where they are). No push, no merge to main, no deploy, no device upgrade, no canary, no remote/host connection.

The host is shared. Before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; use `export PATH=/home/zss/.cargo/bin:$PATH`, `--offline -j 2`, never `--release`; run cargo from `<worktree>/device`. No secret, token, capture byte, file content or command output enters a log, report or evidence file. Every Windows-native case not actually executed is recorded `unexecuted`, never green. `device/kiln/src/plugin.rs` has three sequential owners (Tasks 1, 2, 4); `tests/build.rs` has two (Tasks 3, 6). Never two writers in one file at once. Every subagent must use `provider=opencode-go-vps`, `model=hy4-flash`, `reasoning_effort=max` (per `V1-CLOSURE-SUMMARY.md:95`); 6 cores / 8 GB, one writer per worktree.

## Global Constraints

- The closed `kind` vocabulary (`projects`, `preflight`, `build_started`, `job_status`, `job_logs`, `job_cancel`, `artifacts`, `error`) and the safe error-code grammar `^[a-z][a-z0-9_]{0,63}$` (`device/kiln/src/envelope.rs:8-31,50-64`) do not change. New failure codes must fit the grammar; new success fields are additive and echoed on both sides in the same commit.
- `unknown` is never success: every tool that can return `state:"unknown"` answers with `isError:true` and a typed `unknown_state` code, while `queued/running/succeeded/failed/cancelled` stay `isError:false`.
- Identifiers are bound, never guessed: a response naming a different `job_id`, `project` or `request_id` than the caller sent is refused with the existing `wrong_target` code and no remote content.
- Configured secret values are replaced by `[REDACTED]` before any byte is appended to `build.log` or any JSON envelope is published. Value redaction runs longest-match first (`logs.rs:74-80`); empty values and the marker string are skipped (`logs.rs:445`).
- File reads stay inside the owner-only artifact directory; use `symlink_metadata` and never follow an entry symlink; no error sentence contains a host path, file name, manifest entry or secret value.
- The 4 KiB per-line log cut, 8 MiB log cap, 32-frame/64 KiB-equivalent MCP caps, 1000-entry/512 MiB artifact caps and 8 KiB MCP log page are unchanged.
- No secret, token, file content or raw command output enters a report or evidence file. No `#[ignore]` without a runner. Windows-native behaviour stays `unexecuted` locally.

## Review Focus

These five inputs are the ones the spec implies but the V1 happy path does not exercise. Each line has the task whose tests pin it.

- A remote `job_status`/`job_cancel` envelope with `state:"unknown"` → `isError:true`, code `unknown_state`, no successful payload → Task 1 `an_unknown_status_and_an_unknown_cancel_are_errors_not_successes`.
- A correct-looking envelope for a different job/project/request → `wrong_target` refusal with no remote body → Task 2 `a_log_or_preflight_reply_for_another_target_is_refused`.
- A configured short secret echoed by the build script → neither raw `build.log` nor any MCP payload contains it → Task 3 `a_configured_secret_never_reaches_the_raw_build_log` and Task 4 `a_secret_in_an_object_key_or_bare_value_is_redacted_at_the_mcp_boundary`.
- A manifest whose shape is valid but whose digest does not match the copied bytes, or whose entry is a symlink → `InvalidManifest`, no published items → Task 5 `a_swapped_or_symlinked_artifact_entry_fails_read_back`.
- A `set_running` write failure after the supervisor is detached → child killed and reaped, job terminal failed, no stray process → Task 6 `a_set_running_failure_kills_and_reaps_the_detached_supervisor`.

---

### Task 1: `unknown` is never success at the MCP boundary

**Files:**
- Modify: `device/kiln/src/plugin.rs:481` (`known_state`), `:752-762` (`"job.status"` arm), `:764-773` (`"job.cancel"` arm)
- Test: `device/kiln/tests/plugin.rs` (insert after `truncation_and_unknown_job_state_are_not_reported_as_success`, `:513-552`)

**Interfaces:**
- Consumes: `ToolOutcome::{ok, fail}` (`plugin.rs:357-378`), `known_state` (`plugin.rs:481`), `harness`, `call`, `result`, `content_text`, `cli_envelope`, `exec_response` (`tests/plugin.rs:98-173`).
- Produces: `job.status` and `job.cancel` each return `ToolOutcome::fail("unknown_state", …)` for `state == "unknown"` with the messages `"the job state is unknown"` and `"the cancellation state is unknown"`; all six non-unknown states keep their current `ToolOutcome::ok` payloads. `known_state` keeps accepting `unknown` (it is a truthful durable state at the CLI boundary); the rejection lives in these two arms, as it already does for `build.start` at `plugin.rs:747-749`.

- [ ] **Step 1: Write the failing tests.** Add `an_unknown_status_and_an_unknown_cancel_are_errors_not_successes`: with the fake broker returning `exec_response(&cli_envelope("job_status", json!({"state":"unknown"})), false)` assert `result(&response)["isError"] == true` and `content_text(&response)` contains `unknown_state`; repeat for `job.cancel` with `{"state":"unknown"}`. Add a twin assertion in the same test for `{"state":"succeeded"}` / `{"state":"cancelled"}` asserting `isError == false`.
- [ ] **Step 2: Run to verify RED.** `cd <worktree>/device && PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test plugin --offline -j 2 an_unknown_status_and_an_unknown_cancel` → FAIL: `assert_eq!(result["isError"], true)` sees `false`.
- [ ] **Step 3: Implement.** In each arm, after `known_state(&state)`, add the `state == "unknown"` guard returning `ToolOutcome::fail("unknown_state", …)` with the exact message above. Do not change `validate_envelope`, the CLI producer, or `known_state`.
- [ ] **Step 4: Run GREEN.** Same command → PASS. Then the whole file: `cargo test -p summrise-kiln --test plugin --offline -j 2` → all tests pass including `truncation_and_unknown_job_state_are_not_reported_as_success`.
- [ ] **Step 5: Commit.** `git add device/kiln/src/plugin.rs device/kiln/tests/plugin.rs && git commit -m "fix(kiln): unknown status and cancel are never success"`.

### Task 2: Bind `job.logs` and `preflight` replies to the caller's request id

**Files:**
- Modify: `device/kiln/src/plugin.rs:265-335` (`argv_for`), `:342-355` (`request_id`), `:488-493` (`argv_request_id`), `:503-551` (`validate_envelope`)
- Modify: `device/kiln/src/envelope.rs:1-45` (one additive `request_id` field on the shared response shape)
- Modify: `device/kiln/src/bin/kiln.rs:110-145,176-204` (echo the parsed `--request-id` in `Response::ok`/`Response::failure` data for every command)
- Test: `device/kiln/tests/plugin.rs`, `device/kiln/tests/contract.rs`

**Interfaces:**
- Consumes: `request_id` (`plugin.rs:342`), `argv_request_id` (`plugin.rs:488`), `validate_envelope` (`plugin.rs:503`), `exec_response`, `cli_envelope`, `harness_with`, `Seen` (`tests/plugin.rs:59-152`).
- Produces: `argv_for` sends `--request-id <id>` for **all seven** tools (today only `build.start` does); the CLI parses the optional `--request-id` for all commands and copies it verbatim into the response's `request_id` field; `validate_envelope` compares `envelope.request_id` with `argv_request_id(&argv)` whenever the latter is present, returning `ToolOutcome::fail("wrong_target", "the remote response did not match the requested target")` on mismatch. `build.start`'s existing echo inside `data` stays, so the 7/7 contract `request_id` assertion still holds. No value from the response body is ever printed.

- [ ] **Step 1: Write the failing tests.** Add `a_log_or_preflight_reply_for_another_target_is_refused` in `tests/plugin.rs`: use `harness_with` with a responder that reads the outgoing broker request's argv, replies with `cli_envelope("job_logs", …)` whose `request_id` is `"someone-else"`; assert `isError == true` and `content_text` contains `wrong_target`. Add `every_tool_sends_the_computed_request_id`: for `job.logs` and `preflight`, assert `seen.all()` contains an argv with `--request-id` matching the `request_id` echoed in a successful reply.
- [ ] **Step 2: Run to verify RED.** `cargo test -p summrise-kiln --test plugin --offline -j 2 request_id` → FAIL: no `--request-id` on those argv; mismatched id currently accepted.
- [ ] **Step 3: Implement.** Add the shared `--request-id` append in `argv_for` (compute it once with `request_id(args, call_token)` and reuse it in the `build.start` arm so that arm's id does not change), add the optional field to the CLI response shape, parse it in `src/bin/kiln.rs`, and add the comparison in `validate_envelope`. Keep `deny_unknown_fields` on the shared response type.
- [ ] **Step 4: Run GREEN.** `cargo test -p summrise-kiln --test plugin --offline -j 2 && cargo test -p summrise-kiln --test contract --offline -j 2` → PASS (contract stays 8/8). Then `cargo test -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host --offline -j 2`.
- [ ] **Step 5: Commit.** `git add device/kiln/src/plugin.rs device/kiln/src/envelope.rs device/kiln/src/bin/kiln.rs device/kiln/tests/plugin.rs device/kiln/tests/contract.rs && git commit -m "fix(kiln): bind every tool reply to its request id"`.

### Task 3: Value-aware redaction of the raw build log at rest

**Files:**
- Modify: `device/kiln/src/logs.rs:56-125` (`redact`, `redact_values`, `redact_page`), `:320-395` (`LogCap`, `append_line`, `stream_into_log`)
- Modify: `device/kiln/src/build.rs:55-70` (`RequestDescriptor`), `:192-256` (`start_supervisor`), `:350-400` (`supervise`)
- Test: `device/kiln/tests/build.rs`

**Interfaces:**
- Consumes: `project_secret_values(&config, project)` (`build.rs`), `redact_values` (`logs.rs:74`), `LogCap::new(cap, sidecar)` (`logs.rs:326`), `stream_into_log(reader, file, cap)` (`logs.rs:373`), `RequestDescriptor` (`build.rs:55`).
- Produces: `LogCap::new(cap, sidecar, values: Vec<String>)`; `append_line` applies `redact_values(&line, &values)` before the existing `redact`, then keeps the same 4 KiB cut, cap accounting, single-write framing and truncation marker. The supervisor receives the configured values in the owner-only 0600 `RequestDescriptor` (the same `env.json` secrets, already on disk under the same protection) and passes them to `LogCap`. No value appears in any error sentence or in the descriptor's *display* text.

- [ ] **Step 1: Write the failing test.** Add `a_configured_secret_never_reaches_the_raw_build_log` to `tests/build.rs`: configure a project with a short secret value (e.g. `s3cr3t`), run a build whose script echoes `s3cr3t` on stdout, then read the job's raw `build.log` bytes and assert the secret does not appear and `[REDACTED]` does; assert the 4 KiB line cut and the cap marker still behave as before.
- [ ] **Step 2: Run to verify RED.** `cargo test -p summrise-kiln --test build --offline -j 2 a_configured_secret_never_reaches_the_raw_build_log` → FAIL: raw log contains `s3cr3t`.
- [ ] **Step 3: Implement.** Thread `values` from `project_secret_values` through `RequestDescriptor` → `supervise` → `LogCap::new` → `append_line`; keep `redact_page`/`redact_json_value` unchanged for CLI/MCP reads.
- [ ] **Step 4: Run GREEN.** Same command → PASS. Then `cargo test -p summrise-kiln --test build --offline -j 2` and `cargo test -p summrise-kiln --test preflight --offline -j 2` → all pass.
- [ ] **Step 5: Commit.** `git add device/kiln/src/logs.rs device/kiln/src/build.rs device/kiln/tests/build.rs && git commit -m "fix(kiln): redact configured secrets in the raw build log"`.

### Task 4: Apply the same redaction rules at the MCP boundary

**Files:**
- Modify: `device/kiln/src/plugin.rs:380-430` (`MAX_TEXT_CHARS`, `SECRET_PREFIXES`, redaction helpers), `:787-794` (`safe_message`)
- Reuse (do not duplicate): `device/kiln/src/logs.rs:149-180` (`redact_bare_tokens`), `:224-260` (`redact_assignments`, `is_secret_key`)
- Test: `device/kiln/tests/plugin.rs`

**Interfaces:**
- Consumes: `redact(&payload, &secrets)` call at `plugin.rs:783`, `PluginExecutor::secrets()` (`plugin.rs`), `safe_message` (`plugin.rs:787`).
- Produces: one exported value/key redactor in `logs.rs` used by both `redact_page` and the MCP payload path. It redacts a secret-shaped string when it appears as a JSON **object key** and as a bare token value (the `token=`/`key=`/`secret=`/`password=` prefixes plus the existing shape rule), longest match first. Values never appear in the refusal sentence; over-redaction is preferred. Existing 14 `tests/plugin.rs` security tests and the 38/38 `cli-adversary-v2` shapes keep passing.

- [ ] **Step 1: Write the failing test.** Add `a_secret_in_an_object_key_or_bare_value_is_redacted_at_the_mcp_boundary` to `tests/plugin.rs`: fake broker returns `cli_envelope("job_status", json!({"state":"succeeded","token=abc123":"ok","nested":{"password=xyz":"v"}}))`; assert `content_text` contains `[REDACTED]`, does not contain `abc123` or `xyz`, and does contain `succeeded`.
- [ ] **Step 2: Run to verify RED.** `cargo test -p summrise-kiln --test plugin --offline -j 2 a_secret_in_an_object_key` → FAIL: the token-shaped key/value survives.
- [ ] **Step 3: Implement.** Move the bare-token and key tests in `logs.rs` into `pub(crate)` helpers callable from `plugin.rs`; apply them recursively to object keys and string values in the MCP payload and in `safe_message`. Do not alter `is_error_code`, `validate_envelope` or the closed kind vocabulary.
- [ ] **Step 4: Run GREEN.** Same command → PASS; then `cargo test -p summrise-kiln --test plugin --offline -j 2 && cargo test -p summrise-kiln --test contract --offline -j 2` → all pass.
- [ ] **Step 5: Commit.** `git add device/kiln/src/plugin.rs device/kiln/src/logs.rs device/kiln/tests/plugin.rs && git commit -m "fix(kiln): redact secret-shaped keys and bare values at MCP boundary"`.

### Task 5: Re-verify artifact digests against copied bytes on read-back

**Files:**
- Modify: `device/kiln/src/artifacts.rs:161-219` (`read_manifest`, `validate_entries`), `:280-310` (`collect_artifacts`)
- Test: `device/kiln/tests/artifacts.rs` (28/28 today), `device/kiln/tests/artifacts_integration.rs`

**Interfaces:**
- Consumes: `read_manifest(store_root, job_id)` (`artifacts.rs:166`), `validate_entries` (`artifacts.rs:187`), `ArtifactError::{NoManifest, InvalidManifest, Unavailable}` (`artifacts.rs:58-95`), `artifacts_dir`, `MANIFEST_FILE`.
- Produces: `pub fn verify_entry_bytes(store_root: &Path, job_id: &str, manifest: &ArtifactManifest) -> Result<(), ArtifactError>` called by `read_manifest` after `validate_entries`. For each entry: `symlink_metadata` on the resolved path must report a regular file (never a symlink or directory); the byte length must equal `entry.len`; the SHA-256 of the bounded read must equal `entry.sha256`. Any mismatch is `ArtifactError::InvalidManifest` with the existing safe sentence. The collector's manifest format is unchanged; no new field, no new kind, no new dependency.

- [ ] **Step 1: Write the failing tests.** Add `a_swapped_or_symlinked_artifact_entry_fails_read_back` to `tests/artifacts.rs`: (a) collect a valid manifest, swap two entries' bytes while leaving the manifest untouched → `read_manifest` must refuse; (b) replace one entry with a symlink to a file outside the job directory → refuse; (c) the untouched collection still returns all items. Assert no error message contains a host path or file name.
- [ ] **Step 2: Run to verify RED.** `cargo test -p summrise-kiln --test artifacts --offline -j 2 a_swapped_or_symlinked_artifact_entry` → FAIL: swapped bytes are accepted.
- [ ] **Step 3: Implement.** Add `verify_entry_bytes` and call it from `read_manifest`; use the same bounded reader and `symlink_metadata` discipline the collector uses (`artifacts.rs:433-460`).
- [ ] **Step 4: Run GREEN.** Same command → PASS; then `cargo test -p summrise-kiln --test artifacts --offline -j 2` → 30/30 (28 existing + 2 new) and `cargo test -p summrise-kiln --test artifacts_integration --offline -j 2` → PASS.
- [ ] **Step 5: Commit.** `git add device/kiln/src/artifacts.rs device/kiln/tests/artifacts.rs && git commit -m "fix(kiln): verify artifact digests against bytes on read-back"`.

### Task 6: Dedicated test for kill-and-reap on `set_running` failure (B2 debt)

**Files:**
- Modify: `device/kiln/src/build.rs:192-256` (`start_supervisor`) — extract one injectable seam only
- Test: `device/kiln/tests/build.rs`

**Interfaces:**
- Consumes: `start_supervisor`, `supervisor_may_execute` (`build.rs:327`), `JobStore::set_running` (`jobs.rs:307`), `JobStatus`/`JobRecord`.
- Produces: a private generic seam (e.g. `fn start_supervisor_with<F>(store: &JobStore, …, set_running: F)` where `F: FnOnce(&str, u32, Option<u64>) -> Result<JobRecord, JobError>`) with `start_supervisor` delegating using the real `JobStore::set_running`. On the injected failure, the existing `child.kill(); child.wait();` path (`build.rs:252-253`) runs and the caller still marks the job terminal-failed with the original typed error. No production behaviour change.

- [ ] **Step 1: Write the failing test.** Add `a_set_running_failure_kills_and_reaps_the_detached_supervisor` to `tests/build.rs`: inject a `set_running` that returns `JobError::Io`; assert (a) the spawned child pid is no longer alive after the call, (b) the returned error carries the original failure code and no host path, (c) the job record is terminal `failed` and the project lock is released.
- [ ] **Step 2: Run to verify RED.** `cargo test -p summrise-kiln --test build --offline -j 2 a_set_running_failure` → compile FAIL (seam does not exist).
- [ ] **Step 3: Implement.** Extract the seam with the signature above; keep the supervisor's minimal environment, descriptor and B1 ownership gate byte-for-byte unchanged.
- [ ] **Step 4: Run GREEN.** Same command → PASS; then `cargo test -p summrise-kiln --test build --offline -j 2` → all pass.
- [ ] **Step 5: Commit.** `git add device/kiln/src/build.rs device/kiln/tests/build.rs && git commit -m "test(kiln): pin supervisor kill-and-reap on set_running failure"`.

### Task 7: Windows-target coverage of the pure boundary logic

**Files:**
- Modify: `device/kiln/src/envelope.rs` (`#[cfg(test)] mod tests`), `device/kiln/src/logs.rs` (redaction tests), `device/kiln/src/artifacts.rs` (`validate_entries`/`verify_entry_bytes` tests)
- No new test target; no change to `tests/contract.rs`'s `#![cfg(unix)]` Unix-permission proof.

**Interfaces:**
- Consumes: pure functions only — `is_known_kind`, `is_error_code`, `redact`, `redact_values`, `validate_entries`, `verify_entry_bytes` with in-memory/owned-path fixtures.
- Produces: the same assertions compile and pass for `x86_64-pc-windows-msvc`; no process spawn, no Unix socket, no permission bits. This closes the "CLI↔plugin boundary proven on Linux only" informational residual for the *logic*, and explicitly does **not** claim a Windows host or broker pairing was executed.

- [ ] **Step 1: Write the tests.** Add `#[cfg(test)]` cases in the three module test blocks that pin: `is_error_code` grammar, an `unknown_state` code, `redact_values` longest-match-first, and `verify_entry_bytes` refusing a digest mismatch with an owned temp path. No `std::os::unix` import anywhere in these cases.
- [ ] **Step 2: Run to verify RED.** `PATH=/home/zss/.cargo/bin:$PATH cargo check -p summrise-kiln --all-targets --target x86_64-pc-windows-msvc --offline -j 2` → compile FAIL on the new cases' missing imports/helpers.
- [ ] **Step 3: Implement.** Replace any Unix-only test helper with a portable one; leave production `#[cfg(unix)]` code (process-group kill, ticks) intact.
- [ ] **Step 4: Run GREEN.** The `cargo check` above → exit 0; also `cargo check -p summrise-kiln --all-targets --target x86_64-pc-windows-gnu --offline -j 2` → exit 0; then the Linux unit suite `cargo test -p summrise-kiln --lib --offline -j 2` → PASS.
- [ ] **Step 5: Commit.** `git add device/kiln/src/envelope.rs device/kiln/src/logs.rs device/kiln/src/artifacts.rs && git commit -m "test(kiln): cover boundary logic on a Windows target"`.

### Task 8: Whole-branch gate, real-binary contract sweep and review note

**Files:**
- Modify: `device/kiln/tests/contract.rs` (extend the real-binary assertions for Tasks 1–2 only)
- Create: `.superpowers/worktrees/device-panel-ai-workspace/.superpowers/sdd/2026-11-30-kiln-compile-plugin-v1/v1-1-review.md` (or the equivalent SDD dir in the fresh worktree)
- No new production code here; a production fix found by the gate goes back to its owning task.

**Interfaces:**
- Consumes: Tasks 1–7 `*_for` behaviour, existing `scripts`/harness in `device/kiln/tests/`.
- Produces: `AppState`-free, one audit line per Review Focus item with exact command + evidence path; a full status table for the eight tasks; one explicit `unexecuted` line for canary/Task 8, hosted deployment and Windows-native supervision; a short list stating which V1 residuals remain parked and why (rule 10).

- [ ] **Step 1: Extend the real-binary contract.** In `tests/contract.rs`, assert against `env!("CARGO_BIN_EXE_kiln")` + real `plugin::execute`: `job.status` with an unknown state envelope yields `isError:true` + `unknown_state`, and a mismatched `request_id` yields `wrong_target`; the existing eight checks (closed catalogue, `tool_name == kiln.<name>`, request-id equality, paging, artifacts shape, lost-ack) stay unchanged at 8/8.
- [ ] **Step 2: Run the full gate, serially.** From `<worktree>/device`, with `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0` before each block:
  `cargo test -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host --offline -j 2 && cargo test -p summrise-kiln --test contract --offline -j 2 && cargo test -p summrise-kiln --test artifacts --offline -j 2 && cargo fmt --all -- --check && cargo clippy -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host --all-targets --offline -j 2 -- -D warnings && cargo check -p summrise-kiln --all-targets --target x86_64-pc-windows-gnu --offline -j 2 && cargo check -p summrise-kiln --all-targets --target x86_64-pc-windows-msvc --offline -j 2`
  Expected: all PASS; contract 8/8 (plus the two new assertions), artifacts 30/30, fmt/clippy 0, both cross-checks exit 0.
- [ ] **Step 3: Write the review note.** One line per Review Focus item naming the test that pins it, the full 8-task status table, the parked-residual list with "not reopened (rule 10)", and `unexecuted` for canary / hosted / Windows-native. Never claim deploy readiness.
- [ ] **Step 4: Commit.** `git add device/kiln/tests/contract.rs .superpowers/worktrees/device-panel-ai-workspace/.superpowers/sdd/2026-11-30-kiln-compile-plugin-v1/v1-1-review.md && git commit -m "docs(kiln): record V1.1 honesty gate evidence"`.

---

## Task Ordering and Dependencies

| Task | Depends on | Parallel-safe lane | Reason |
| --- | --- | --- | --- |
| 1 | fresh worktree from `f9864c14` | A (`plugin.rs` first owner) | Smallest, fully local; pins the "unknown never success" rule the rest follow. |
| 2 | 1 | A (`plugin.rs` second owner) | Touches `plugin.rs` + CLI envelope on both sides; must be one writer/commit. |
| 3 | — | B (logs + supervisor descriptor) | Disjoint from `plugin.rs`; shares `tests/build.rs` with Task 6 only. |
| 4 | 2, 3 | A (`plugin.rs` third owner) | Reuses the portable redaction helper Task 3 exposes; sequential after Task 2 and gated on Task 3's helper. |
| 5 | — | C (artifacts) | Disjoint module and test file; can start immediately. |
| 6 | 3 | B (`tests/build.rs` second owner) | Follows Task 3 in the same lane; only extracts a seam. |
| 7 | 2, 3, 5 | D (portable unit tests) | Needs the new helpers to exist before porting their tests to a Windows target. |
| 8 | 1–7 | merge gate | Sole owner of `tests/contract.rs` and the review note. |

**Dispatch now: Task 1 alone, one writer.** After it is reviewed, Tasks 2, 3 and 5 may start simultaneously in three separate worktrees (A/B/C); Task 4 follows Task 2 in lane A and waits for Task 3's shared helper, Task 6 follows Task 3 in lane B, Task 7 follows 2+3+5 in lane D. Merge lanes before Task 8. No dependency or Cargo.toml changes, so no `device/Cargo.lock` resolution is expected. Each task has its own RED→GREEN evidence and commit, so a reviewer can reject one without disturbing its neighbours.

## Known Risks

1. **Wire-shape drift in Task 2.** Sending `--request-id` for all seven tools and echoing it in the shared response touches both `plugin.rs` and `src/bin/kiln.rs`; a half-landed change silently breaks the closed-envelope contract. Mitigation: one commit owns both sides, `tests/contract.rs` stays 8/8, and Task 8 re-runs the real-binary contract before anything is called done. V1 is not deployed (`envelope.rs:1-5`), so there is no compatibility obligation to an older CLI.
2. **At-rest secret threading in Task 3.** The detached supervisor is a separate process; moving configured secret values through the owner-only 0600 `RequestDescriptor` must not create a second, wider copy of them or put a value in an error sentence. Mitigation: the descriptor already lives under the same protection as `env.json`, the test reads only the raw log bytes, and the value-aware helper's existing tests (`logs.rs:421-445`) pin empty-value/marker handling. If a clean seam cannot be found without widening exposure, stop Task 3 and park the at-rest residual again with a written cost — do not approximate.
3. **Reopening accepted debt.** Six V1 residuals carry explicit rulings (`final-review-2.md:83-92`). This plan touches only four (unknown-as-success, digest-vs-bytes, at-rest log, B2 test debt) plus the two identifier/redaction minors; it must not quietly drag in the single-process `JobStore`, retention caps, `DeviceConfig`, hosted canary or the symlink-TOCTOU *ruling*. Mitigation: the "Deliberately NOT reopened" paragraph above is copied into the Task 8 review note, and a reviewer rejecting scope creep is expected.
