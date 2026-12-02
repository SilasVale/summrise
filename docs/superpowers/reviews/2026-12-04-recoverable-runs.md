# Recoverable Runs — whole-branch gate review note (APPROVED, GATE PASS)

Date: 2026-12-04 (UTC). Gate head: `ae8934e3` (`test(runs): use a slice in the status page bound test`), branch `feat/recoverable-runs`, worktree `/home/zss/summrise-product/.superpowers/worktrees/recoverable-runs`, base `6176ce20`. Prior fixes in this branch's ancestry: `f0d5856b` (`fix(console): describe the new runs.status tool`). Tree clean at gate head; no push, merge, deploy, device upgrade or production edit was performed by Task 8.

## Scope

M2 delivers **executor-confirmed identity, idempotency and honest status** for `runs.exec` plus a bounded read-only `runs.status`:

- A retry with the same idempotency key returns the first run's id/state only when the full canonical request matches byte-for-byte; a reused key with a different request is a typed `idempotency_conflict` refused before spawn. `wait: false` returns `{id, state: "accepted", accepted: true}` immediately and reaps in a worker through the same single finish seam.
- Unconfirmed terminal state is `unknown`, never success, never an invented exit code; output pages are bounded and an over-old cursor is `pruned`, not an empty page.
- All wire changes are **additive optional args** (`idempotency_key`, `wait`) and one new read-only tool; the durable shape (`runs.jsonl`/`runs.1.jsonl`, `PREVIEW_CHARS`, 1 MiB heads, `HISTORY_LINES = 10_000`, `history_recorded`, `ToolError` vocabulary) is byte-identical. **No persisted format change, no new dependency, no `Cargo.toml`/`Cargo.lock` change, no schema-version bump, no fixture reclassification.**

## Task status and verdicts

| Task | Commit | Verdict | Findings carried forward |
|---|---|---|---|
| T1 — boot-scoped live-run store | `f27e0af7` | **APPROVED** (`review-runs-t1.md:7`) | 0 Critical/High/Medium; L1 store-API id reuse (not reachable via monotonic production ids), L2 post-eviction key replay can spawn twice; cursor-window ruling confirmed; dead-code narrowing tracked. |
| T2 — record run lifecycle | `7ae5ef72` | **APPROVED** (`review-runs-t2.md:8`) | 0 Task-2-introduced findings; accept placed after successful spawn (constraint + named test override ambiguous prose); forward obligations to T3 (pre-spawn accept, `remove`, typed refusals). |
| T3 — executor-confirmed idempotency | `21e9a536` | **APPROVED** (`review-runs-t3.md:8`) | 0 blocker/high/medium; **L1 boot-scoped dedupe = M3/hosted limitation**; I1 typed-refusal wording, I2 legacy wrapper, I3 replay audit hand-off, I4 Linux-only, I5 schema cap counts code points. |
| T4 — non-blocking accept | `b2b5d2de` | **APPROVED** (`review-runs-t4.md:8`) | 0 blocker/high/medium/low; **detached worker / orphan-child limitation accepted with mandatory wording** (below); thread-creation fallback; legacy wrapper interim; Linux-only. |
| T5 — bounded `runs.status` | `bfe188d1` | **APPROVED** (`review-runs-t5.md:3`) | 0 defects; cursor-echo obligation verified statically and dynamically; 5 informational forward obligations; MCP boundary tested via real `runs::call`. |
| T6 — capability declaration | `e429aec1` | **APPROVED** (`review-runs-t6.md:3`) | 0 defects; fourth read-only non-destructive `ToolDef`, honest schema/GUIDE, exact `tools/list` order; 5 informational items. |
| T6-F1 — ExemptRead registration | `009a3c93` | **APPROVED** (`review-runs-t6.md:3`) | 0 defects; 57-tool catalogue (`1 + 20 + 36`), four stale vectors fixed, no assertion weakened; authorization delta ruled narrow and intentional. |
| T7 — summary/verb + audit honesty | `338a52ce` | **APPROVED** (`review-runs-t7.md:3`) | **L1 verb parity compares name→value, not order** (latent hardening note); replay-honesty ruling; `run_failed` reuse; `set_state` seam; Linux-only. |
| Gate fix — console describe sentence | `f0d5856b` | **VERIFIED by final gate** | Gate-found defect from the first whole-branch run: `activity::tests::every_registry_tool_has_a_sentence` lacked a sentence for `runs.status`; now `ok` (log line 57). |
| Gate fix — clippy in bound test | `ae8934e3` | **VERIFIED by final gate** | Gate-found defect from the second run: `--all-targets` clippy `useless_vec` at `capabilities/runs.rs:3194` in T5's `a_status_page_is_bounded_and_says_when_it_cut`; now `&[b'a'; 100]`, clippy exit 0 (log lines 2613–2615). |

All prior task reviews are in `/home/zss/summrise-product/.superpowers/sdd/review-runs-t1.md` … `review-runs-t7.md`. None reopens an owning task.

## Review Focus audit (test + command + evidence)

| # | Focus / pinning test | Command | Evidence |
|---|---|---|---|
| 1 | Two clients, one key: `a_replayed_key_returns_the_same_id_without_a_second_spawn`, `a_key_reused_with_a_different_request_is_an_idempotency_conflict` (T3) — one id, replay `Succeeded(0)`, one counter line, one history row; changed request refused before spawn | `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 idempotency` (6/6) | `review-runs-t3.md:26,36`; `runs-t3-report.md`; gate log `step1-check-sh.log` |
| 2 | Lost response: `an_unconfirmed_live_run_is_unknown_not_success` (T2), `a_status_for_an_unknown_run_is_an_error_with_no_fabricated_exit_code` (T5) — re-ask by id returns executor's real state; unknown is a typed error with no exit code or output | `cargo test ... runs_live_lifecycle` (4/4); `cargo test ... runs_status` (7/7) | `review-runs-t2.md:69`, `review-runs-t5.md:30`; gate logs `step1-check-sh.log`, `step3-cargo.log` |
| 3 | Long output: `output_is_bounded_and_an_old_cursor_is_pruned` (T1), `a_status_page_is_bounded_and_says_when_it_cut` (T5) — 64 KiB page with `truncated:true`, too-old cursor reports `pruned` and returns the retained tail | `cargo test ... runs_live` (7/7); `cargo test ... runs_status` (7/7) | `review-runs-t1.md:50-59`, `review-runs-t5.md:31,49-56`; `step3-cargo.log` |
| 4 | Spawn refusal / restart: `a_pre_spawn_refusal_creates_no_live_run` (T2), `a_fresh_store_has_no_live_run` (T5) — no live run on pre-spawn refusal, later status is `no_such_run`, never false failed/completed | `cargo test ... runs_live_lifecycle` (4/4); `cargo test ... runs_status` (7/7) | `review-runs-t2.md:41`, `review-runs-t5.md:30`; `step3-cargo.log` |
| 5 | Catalogue/audit drift: `the_status_verb_is_present_in_both_catalogues`, `an_unknown_end_line_is_not_success` (T7) — 11 fixtures/14 verbs in both catalogues, unknown/failed end line never success | `node scripts/check-activity-contract.mjs`; `cargo test ... operation_summary_tool_verb`; `cargo test ... end_line` (3/3) | `review-runs-t7.md:32-42,70`; `step2-chain.log`; gate log `step1-check-sh.log` |

The Review Focus is fully pinned; no test was loosened, skipped, retried-with-threshold or reclassified.

## Bounded evidence

| Bound / surface | Value and pinning |
|---|---|
| `LIVE_MAX_RUNS` | `64` — boot-scoped `VecDeque`, oldest accepted evicted first (`device/device/src/runs_live.rs:20`; `review-runs-t1.md:36,41,78`). |
| `LIVE_MAX_OUTPUT_BYTES` | `64 * 1024` — sliding tail retained with private `output_base`; front-drain and skipped appends set `output_truncated` (`runs_live.rs:24,230-249`; `review-runs-t1.md:42,52-59`). |
| `LIVE_MAX_KEY_BYTES` | `128` **bytes** (`key.len()`, not code points); over-long key → `InvalidKey` before any lock/mutation, never truncated or stored (`runs_live.rs:28,181-185`; `review-runs-t1.md:40`; schema `maxLength: 128` counts code points — `review-runs-t3.md:58`). |
| `LIVE_MAX_STATUS_PAGE` | `64 * 1024` — `stop = (offset + page_cap).min(retained)`; page never exceeds the cap (`runs_live.rs:31,141-164`; `review-runs-t5.md:31,72`). |
| Cursor semantics | `StatusPage.cursor` **echoes the requested value**; on a pruned page the returned bytes begin at the private `output_base`, not at `cursor`. The wire echoes `requested_cursor` and forbids computing `cursor + output.len()`. Tests assert `0 + 65536 != 100` and a nonzero non-pruned echo (`cursor: 2 → "llo\n"`) (`review-runs-t1.md:59`; `review-runs-t5.md:41-56`). |
| Resume via pruned + `next_cursor` | `pruned: true` is the sole honest label that bytes are a retained tail; `next_cursor = Some(base + stop) > cursor` whenever more remain, `None` on the final page — strictly monotonic, no infinite loop (`review-runs-t1.md:57`; T1 4-byte-cap test `runs_live.rs:347-357`; `review-runs-t5.md:73`). |
| `runs.status` wire fields | `{id, state, exit_code, output, cursor, next_cursor, truncated, pruned, history_recorded}` — exactly nine fields. `exit_code` is `json!(code)` only for `Succeeded(code)`, `null` otherwise. `failed`, `unknown`, and absent id are `ToolError::Declined` with `data: None`, no output bytes, no fabricated exit code. `history_recorded` is a read-only `Runs::get` on this device's own durable row (`runs.rs:3596-3654`; `review-runs-t5.md:28-35`). |

## Gate evidence (fresh from worktree at `ae8934e3`)

Serialization discipline: `ps -eo comm | grep -cE '^(cargo|rustc)$'` = 0 before each cargo block (and a quiet-browser wait before the Node retry); `PATH=/home/zss/.cargo/bin:$PATH`; cargo `--offline -j 2`, never `--release`; Node `--test-concurrency=1`. Durable logs: `/home/zss/summrise-product/.superpowers/sdd/evidence/recoverable-runs/final2/`.

| Block | Command | Exit | Result |
|---|---|---:|---|
| 1 | `scripts/check.sh` | **0** | **13/13 steps exit 0**, 52 `test result: ok`, **0 `FAILED`**, final line `check: every command passed`; device bin 1075 passed / 0 failed / 2 ignored. |
| 2 | `node scripts/check-activity-contract.mjs` + `node --test --test-concurrency=1 scripts/*.test.mjs` + console `typecheck && test` | **0** | `11 fixtures, 14 tool verbs`; Node 254 pass / 0 fail; `tsc --noEmit` clean; 89 test files / 1865 tests passed. |
| 3 | `cargo test -p summrise-core` + full device bin | **0** | core 134 passed / 0 failed / 0 ignored; bin 1075 passed / 0 failed / 2 ignored. |
| 4 | real headless Chrome `device_ui_browser_acceptance` | **0** | `driver.exit=0`, overall `status:"pass"`, 66 cases / 36 interactions; `realBrowser:true`, `distinctCastFrames:2`, `pageChangedBetweenFrames:true`, `controlledFixture:false`. |
| 5 | render + `scripts/layout-gate.mjs /tmp/runs-final-pages 390 1280 1440` | **0** | 6 pages rendered; `6 pages x 390/1280/1440 -> 0 failure(s)`. |

Honest retry record: the first two whole-branch attempts found real defects and were **not** called green — attempt 1 failed at the console `describe` sentence for `runs.status` (fixed in `f0d5856b`), attempt 2 failed at `--all-targets` clippy `useless_vec` in T5's bound test (fixed in `ae8934e3`). A third attempt at Gate 2 hit the known intermittent `owned Chromium required signal fallback` browser-teardown race (5 then 1 teardown failures, no assertion failures), documented in `review-runs-t7.md:64` and this note's limitations; the final attempt passed 254/254 in a quiet window (`chrome=0`, `cargo=0`, load 2.21). No assertion, fixture, retry threshold or gate command was weakened. The two earlier failure logs are preserved as `step1-check-sh.log`/`step1.exit` in the `recoverable-runs/` and `recoverable-runs/final/` evidence directories; the two flake logs are `step2-chain-attempt2-flake.log` and `step2-chain-attempt4-flake.log`.

## CARRY-FORWARD LIMITATIONS (rulings — none reopens an owning task)

1. **Boot-scoped 64-entry dedupe (M3/hosted limitation).** Dedupe lives only in the 64-entry boot-scoped in-memory `LiveRuns`; FIFO eviction or a device restart discards the key. **A lost-response retry after a restart CAN spawn a second process**, and a key replayed after eviction can create a new run. This must be stated explicitly **before hosted rollout**; hosted must either persist dedupe or carry the warning in client-facing text (T3 `L1`, `review-runs-t3.md:49-50,63`; T4 concern 5).
2. **Detached worker / orphan child — mandatory wording (T4 `I1`, `review-runs-t4.md:35-37`).** Verbatim:

   > **Task 4 accepted runs are boot-scoped, not exit-durable.** With `runs.exec` `wait: false`, the wire answer `{id, state: "accepted", accepted: true}` is returned before the child finishes; the child is owned by a detached `std::thread` worker that device shutdown does not join. If the device exits between accept and reap, the terminal live state and the durable `runs.jsonl` row are **not guaranteed** to be written, and on Linux the child is reparented to init and may outlive the device as an orphan (no persistent zombie is expected because init reaps it); on Windows the child is not killed by device exit. This is an inherent limitation of the boot-scoped in-memory `LiveRuns` design (plan Global Constraints: "A device restart means no live record, never an invented terminal state"), not a Task 4 defect; no join-on-shutdown or child-supervisor/reaper-ownership path exists in Tasks 1–8. Clients must treat `accepted` as non-durable until they observe a terminal `runs.status` state or a `runs.get` row. Deciding whether a future hosted/device supervisor should join workers or kill the child process group at exit is deliberately deferred, not silently assumed.

3. **Thread-creation fallback.** If the worker thread cannot be created, `wait:false` reaps synchronously via the same `finish` seam and returns a real `Completed` answer — accurate, but it **can make `wait:false` block** under resource pressure (`runs.rs:792-803`; `review-runs-t4.md:39-41`). Capture-thread creation failure remains a pre-existing, unchanged risk for every wait mode.
4. **Replay honesty.** A `Succeeded(0)` replay **SHOULD render success** — audit `ok:true`, no `error_kind`, `outcome:"succeeded"`, the one `run_id` — because the run genuinely succeeded once; marking it `run_failed` would be false. A non-success replay renders `ok:false` `run_failed` (`failed|timed_out|signalled|cancelled`) or `unknown_result` (`unknown`), with **no exit code** and no success wording (`review-runs-t7.md:44-58,71`; T7 real-HTTP tests `a_replay_end_line_is_neither_success_nor_executed_failure`, `an_unknown_end_line_is_not_success`).
5. **`call.finished ok` semantics.** `ok:true` on the `call.finished` journal event and `Ok(CallToolResult)` on the client answer mean **the tool call was served with a valid response**, **not** that a child executed successfully. The device journal row and console audit line are joined by trace; the **audit end line is the authoritative honesty surface** (`mcp.rs:652-657,1222-1237`; `review-runs-t7.md:50-52,85`). Journal-only readers see no `outcome`/`error_kind`; adding them is an optional future enhancement, not a T7 change.
6. **`runs.status` is ExemptRead (T6-F1 ruling).** The only security delta is removal of the transaction gate (`resolve_txn` → `None`, `admit_txn` → `Ok(None)`). Endpoint authentication (install token / signed grant), unknown-tool denial, `authorize()` (grant covers the tool, non-expired, non-destructive → Allow), registry resolution and `call.started`/`call.finished` audit (with `txn: none`) **all remain**. An anonymous or no-grant caller is still denied before dispatch (`review-runs-t6.md:53-73`).
7. **T7 Low L1 — verb parity compares name→value, not order.** `check-activity-contract.mjs:763-774` and `activity_contract.rs:1303-1321` compare name→value maps, so reordering either gated 14-verb list without changing keys/values would pass both gates. No drift exists today (both literals are manually identical); harden with an ordered-key assertion in a future task (`review-runs-t7.md:80-81`).
8. **Legacy `Runs::exec` wrapper.** Kept only for direct test call sites with `#[allow(dead_code)]`; it panics with a guidance message on `Accepted` rather than fabricating a result, and is unreachable from the wire path (`runs.rs:493-510`; `review-runs-t4.md:23,45`). Retiring it after migrating those tests is deferred cleanup, not a blocker.
9. **Linux bin tests only.** All Rust tests are `#[cfg(unix)]` and ran on the Linux build host with toolchain 1.98.1; no installed Windows device, native helper, canary or hosted path was exercised (`review-runs-t7.md:87`, T1–T6 reports).
10. **Intermittent browser-teardown flake.** `owned Chromium required signal fallback` at `scripts/device-ui-browser.mjs:595` is a 3-second `Browser.close` exit race under host load, unrelated to activity-contract or runs code; it produces teardown errors, not assertion failures. Observed twice in Gate 2 and cleared on a quiet re-run; no threshold or fixture was changed (`review-runs-t7.md:64`).

## Honesty and deliberately not reopened

- **Unexecuted:** installed-device, Windows-native, native-helper, canary and hosted acceptance. No deploy-readiness claim is made. The Chrome result is a **real `/usr/bin/google-chrome-stable` headless binary on this build host** (`realBrowser:true`, two distinct cast frames), **not an installed device**.
- **No push, merge, deploy, device upgrade, release build or production edit** was performed in Task 8. The gate-found defects were fixed by their owning follow-up commits, not by this note.
- **No run output, key body or token entered an evidence file.** Logs record counts, exit codes, paths and tool names only.
- **Deliberately not reopened** (PRODUCT.md rule 10): durable history shape and at-rest format, bus/UTF-8 reliability work, UI work, hosted multi-tenant isolation, and deployment/upgrade. M3/hosted dedupe, worker join-on-shutdown and verb-order hardening are carried forward above, not silently assumed.
