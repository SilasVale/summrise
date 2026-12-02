# Console Run Recovery — whole-branch review note (Task 9)

Branch `feat/console-run-recovery`, worktree `.superpowers/worktrees/console-run-recovery`.
True final HEAD `6d257c54` (base `a7b383e1`; T1 `447e7b00`, T5 `b2f834ee`, T3 `ee7eeab6`,
T1-F1 `94eb9ae1`, T2 `68a1ede1`, T2-F1 `3ec4f6e7`, T4 `891ef542`, T6 `b72af1cd`,
T7 `b82c68e6`, T8 `5cd06621`, T8-F1 `6d257c54`); unpushed and unmerged. `git log --oneline -1`
and `git status --porcelain` were verified at the start: HEAD matched, tree clean. No push, merge,
deploy, assertion weakening or production-source change was made by this task.

## Step 1 — failing check (as required)

`test -f docs/superpowers/reviews/2026-12-08-console-run-recovery.md` → **exit 1, file absent**.
The note was created only after that check failed.

## Step 2 — whole-branch gate, serial, exact observations

Cargo/rustc guard on the shared build host: `ps -eo comm | grep -cE '^(cargo|rustc)$'` returned
**5** at precondition, **9** immediately before `cargo test`, **1** after it and **1** before
fmt/clippy. Other agents' builds were running throughout; per the plan the two Rust gates were
therefore run with `-j 2` and the count is recorded here rather than presented as a quiet host.

| # | Command (from the worktree root) | Exit | Observed counts |
|---|---|---:|---|
| 1 | `npm --prefix device/console/web run typecheck` | 0 | `tsc --noEmit`, no diagnostics |
| 2 | `npm --prefix device/console/web test` | 0 | **92** test files, **1907** tests passed, 0 failed (132.41 s) |
| 3 | `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser` | 0 | REAL headless Chrome; `browser-gate: PASS — 283 steps`; `rendered.json` `passed=true`, **164** checks; 21 bytes written; marker echoed; too-old cursor refused 1×; 1 limited read from 1024; stream resumed at 1050; 1 planted 500 excused. Screenshots written to the gate's fresh temporary output directory. |
| 4 | `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2` | 0 | **515** passed (194 + 1 + 305 + 15 + 0 across the targets), 0 failed, **2 ignored**; the 194-test binary took 1272.40 s and the 305-test binary 326.48 s under host load |
| 5 | `cargo fmt --manifest-path device/Cargo.toml -p summrise-console -- --check` | 0 | no diff |
| 6 | `cargo clippy --manifest-path device/Cargo.toml -p summrise-console --all-targets --offline -j 2 -- -D warnings` | 0 | `Finished dev profile` in 42.46 s, zero warnings |
| 7 | `node scripts/check-console-logic.mjs` | 0 | `console-logic: ok — source a276b747dd69…, wasm 20870 B, inlined 20870 B, glue patched` |
| 8 | `node scripts/check-architecture.mjs` | 0 | `architecture: ok — 16 workspace packages, 27 workspace dependency edges, 0 upward` |
| 9 | `node --test --test-concurrency=1 scripts/*.test.mjs` | **1** | **254** tests, **249** pass, **5 fail** — all 5 in the untouched `scripts/device-ui-browser.test.mjs` with `owned Chromium required signal fallback` (`Browser.close` teardown race, `scripts/device-ui-browser.mjs:595`). No console-run-recovery test failed. |
| 10 | `git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock` | 0 | **empty** — no dependency or lockfile change |

`device/console/web/node_modules` was already a symlink to the main worktree's gitignored install;
no source or lockfile was changed for it.

### Browser-gate recovery case (T9 fixture) and a real inconsistency

One fixture case was added beside the `runs.exec` in-flight case in `browser-gate.mjs`: a bounded
`runs.status` answer of `state:"unknown"`, a finished `runs.exec` frame carrying
`error_kind:"unknown_result"` / `outcome:"not confirmed"` with transport `ok:true`/200, and a
Runs-leg press of **Check status** that asserts exactly one bounded read, one neutral warning chip
reading "The result is not confirmed", no `Observed exit` line and no success claim. The passing
run logged both new steps:
`the lost runs.exec answer closed as an honest unknown verdict…` and
`Check status on the uncertain run answered once and drew "…" in a warning chip with no exit or
success wording`. All pre-existing cases and assertions were kept unchanged.

**The committed `device/console/web/dist/index.html` was stale**: timestamped 04:38, before the
T5–T8 source commits (05:21–05:42), containing zero occurrences of `Check status`, `not confirmed`,
`unknown_result` or `Run status`. Two gate runs therefore failed at the new case (first at the
missing enabled button, then at the wait for it) — not because the branch was wrong, but because the
gate serves the committed single-file bundle. `npm --prefix device/console/web run build` (exit 0)
regenerated that tracked artifact (the gate itself instructs "build the page first"); the third run
passed. The regenerated artifact is included in this change so the gate is reproducible from the
commit. This is a build-artifact refresh derived from already-approved source, not a new production
decision — but it is a deviation from the nominal two-file T9 file list and is flagged here.

Two **post-commit reproducibility re-runs** of the browser gate were attempted from the clean
committed tree under a host load of 11–17 concurrent cargo/rustc processes. Both exited 1 for
reasons unrelated to this branch: the first timed out at the pre-existing A3 matrix leg waiting for
`main[data-ui-surface="memory"]` (the new recovery steps had already passed), and the second timed
out launching Chrome itself (`dbus` connect error in the launcher). No assertion was changed; the
passing evidence above was produced by the identical gate and bundle bytes on the earlier run.

The plan's expected strings `driver.exit=0`, `results.json status pass`, `realBrowser:true` and
"distinct cast frames ≥2" belong to the **device UI browser acceptance** test (ignored Rust test,
`SUMMRISE_DEVICE_UI_OUT`), which is operator-gated and **unexecuted** here. This gate produced its
own evidence instead: real `/usr/bin/google-chrome`, exit 0, `rendered.json passed=true` with 164
checks and 283 steps. Those fields were not fabricated.

### Evidence scan

The gate's JSON evidence was scanned for tokens, keys, command bodies, secrets, host paths and
output previews. No token value, no encoded command body, no output preview and no secret appeared.
The gate's own `inputs.json` records three provenance paths by design (`html`, `playwright`,
`executable`) — pre-existing harness behaviour, not introduced by the recovery case; none is copied
into this note or the report.

## Review Focus — five verdicts, each with named tests

1. **Lost answer after `runs.exec` → same idempotency key, "Check status" not a blind retry — PASS.**
   T3 `a second submit reuses the same key within one attempt` (`RunForm.integration.test.tsx:132`),
   T4 `an outcome_unknown answer offers a status check, not a retry`
   (`RunForm.integration.test.tsx:198`), and the new T9 browser-gate recovery case (both new steps
   appeared in the passing run). One press made exactly one `runs.status` read.
2. **Refused status (no_such_run / offline / uncovered tool) → honest refusal with a next action,
   never empty success or invented exit — PASS.** T1 `an accepted run is not a finished result`
   (`runFormat.test.ts:5`), T2 `a no_such_run refusal never becomes an empty success`
   (`runStatus.test.ts:51`, strengthened by T2-F1's `fromDevice` guard on the real wire sentence),
   T2 `a transport failure is not a terminal state` (`runStatus.test.ts:89`).
3. **`unknown` replay / audit `unknown_result` → neutral "not confirmed", neither ok nor failed — PASS.**
   T6 `an_unknown_run_answer_yields_the_unknown_result_verdict` (`device/console/src/http.rs:8368`),
   T7 `an unknown result is neither ok nor failed` (`sessionActivity.test.ts:445`), T7
   `the audit and the activity agree on one verdict` (`sessionActivity.test.ts:467`). The browser
   gate's unknown status cut a warning chip, not an ok/bad one.
4. **Credential-shaped argument, host path or output preview → no verdict/chip/detail/log repeats it
   — PASS.** T2 `a status answer never renders a command or output body`
   (`runStatus.test.ts:103`), T8 `a status row has no command no output and no path`
   (`RunsPage.test.tsx:771`), plus the T9 report scan above (clean).
5. **Malformed JSON / no run named → "not confirmed", no invented state — PASS.**
   T6 `a_malformed_run_answer_is_unknown_not_success` (`device/console/src/http.rs:8392`), T7
   `a malformed frame is neither ok nor failed` (`liveActivity.test.ts:592`).

## Per-task verdicts

- **T1 `447e7b00` — APPROVED.** Closed six-state vocabulary and strict `runStateOf`; `runFormat.test.ts` green (9 tests).
- **T3 `ee7eeab6` — APPROVED.** One idempotency key per attempt; `RunForm`/`ToolsTab` integration green.
- **T1-F1 `94eb9ae1` — APPROVED.** Numeric u64 cursor accepted, fabricated exit refused; `runFormat.test.ts` green (9 tests).
- **T2 `68a1ede1` — CHANGES REQUIRED**, then **T2-F1 `3ec4f6e7` — APPROVED** with the real-wire ruling: the `no_such_run` refusal is recognised only from a device-originated `ToolError` whose message matches the documented sentence; a look-alike refusal from another source is not promoted to a terminal state. `runStatus.test.ts` (7 tests) and `toolNames.test.ts` (4 tests) green.
- **T4 `891ef542` — APPROVED.** `an_outcome_unknown_answer_offers_a_status_check_not_a_retry` green.
- **T5 `b2f834ee` — APPROVED.** Fixed limitation copy in one source; `runHonesty.test.ts` green (6 tests). See carry-forward: this copy is **not** a discharge of the hosted/client-facing obligation.
- **T6 `b72af1cd` — APPROVED.** One pure Rust verdict on the live edge; named Rust tests green in the 305-test binary. Integer values above `i64::MAX` fall back conservatively to `unknown_result`.
- **T7 `b82c68e6` — APPROVED.** One guard order in `toneOf`/`outcomeOf`; `liveActivity.test.ts` (24), `sessionActivity.test.ts` (20), `sessionSpine.test.ts` (20) green.
- **T8 `5cd06621` — CHANGES REQUIRED**, then **T8-F1 `6d257c54` — APPROVED**, M1 closed: a stale record cannot leak a status answer; `clearStatus()` runs on replacement and the action is disabled while `runs.get` is pending. `RunsPage.test.tsx` green (32 tests), plus the real-browser Check status press above.

## Unexecuted (never recorded green)

Windows-native builds and runs; installed-device acceptance; native helper; canary/Task 8;
hosted / multi-user service; **every** merge, push and deploy. The device UI browser acceptance
(`driver.exit`, `realBrowser`, cast frames) is likewise unexecuted here. All Rust tests were Linux
bin tests on this build host; the browser gate is a real headless Chrome on this build host, not
device acceptance.

## CARRY-FORWARD (unchanged, still owed)

- The **512-row boot-scoped dedupe residual** from Restart-safe Runs is unchanged: dedupe is
  boot-scoped, so a lost-response retry after a restart can still spawn a second run until the
  Restart-safe Runs workstream lands. Hosted must persist dedupe or carry the warning in
  client-facing text.
- The **detached-worker / orphan-child and thread-creation-fallback limitations** from
  `.superpowers/sdd/RUNS-CLOSURE.md:69-73` are unchanged. They **still must reach hosted rollout
  and client-facing text** before new-user paths open. T5's fixed copy is **not sufficient**: the
  verbatim warning owed at rollout is that accepted runs are boot-scoped and not exit-durable,
  the terminal live state and durable `runs.jsonl` row are not guaranteed if the device exits
  between accept and reap, on Linux the child may be reparented to init and outlive the device,
  on Windows device exit does not kill it, and no join-on-shutdown or supervisor/reaper ownership
  path exists in Tasks 1–8.
- T2-F1 **I1**: both load-sensitive flakes (`ActivityTimeline` 5 s, `DeviceCard` timing) were
  isolated and green; neither threshold nor fixture was weakened.
- T6: an integer above `i64::MAX` maps to `unknown_result` — conservative, never a fabricated exit.
- T7 **L1**: a future producer of `error_kind` from a tool other than `runs.exec` needs a
  `tool === "runs.exec"` guard at the live-edge reader.
- T8-F1: a rare pre-existing focus-test flake was observed **1 in 55** runs; no assertion changed.
- T2-F1: the `fromDevice` and answer-body guards are correct but are **not covered by committed
  tests** — only scratch probes. A future task should pin them in `runStatus.test.ts`.

## Honest scope sentence

An honest console row proves what the device asserted about a run — not that the command was
correct, that output was complete, or that an accepted run is durable.
