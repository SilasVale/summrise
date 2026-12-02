# Panel Stage 4 — whole-branch gate and review note

Status: **code-complete + GATE PASS; review-note doc only; unpushed / unmerged; no deploy, device upgrade or canary.** Date 2026-12-01 (UTC).

## Scope

Panel Stage 4 adds a bounded, read-only before/after file diff to the device panel's Files pane, attributed to the work session that made the write. Seven tasks: a boot-scoped baseline store, capture at the `files.write` seam, a pure bounded UTF-8 diff engine, a loopback panel-token-gated endpoint, SSR markup, fetch/stale-guard/focus behaviour, and semantic/real-browser/layout gates. The diff never carries a host path, captured byte or cross-session line text; there is **no write/undo route** and no implicit work session for a person's own clicks.

This Task 8 changes **no production code** and only creates this review note. No push, merge, deploy, device upgrade or canary was performed.

## Branch and head facts (verified directly in the worktree)

- Worktree `/home/zss/summrise-product/.superpowers/worktrees/panel-stage4`, branch `feat/panel-stage4`, gate head **`e4d62014`** (this note is committed on top of it; all of T1–T7 are already in its ancestry, ahead of the Stage 3 final head `6176ce20`).
- `git rev-list --count 6176ce20..e4d62014` = **8 linear commits**: T1 `c278046b`, T2 `548ab914` (cherry-pick of lane-B `bd6cb5ad`), T3 `5d47b36e`, T4 `6ba6efbb`, T5 `4c68d958`, T5-F1 `c9081fdd`, T6 `363ae66f`, T7 `e4d62014`. Zero merge commits. T5's one Critical (T5-G1: no `path=` token on real `files.write` audit rows) was closed by T5-F1.
- The tree was clean before the gate and after it; this note is committed alone on top of `e4d62014`.

## Seven-task status table

| Task | Commit | Verdict (independent review) | Owner / evidence |
|---|---|---|---|
| T1 — boot-scoped bounded baseline store | `c278046b` | **APPROVED** | `.superpowers/sdd/review-panel-s4-t1.md`; `panel-s4-t1-report.md` |
| T2 — pre-write baseline at `files.write` seam | `548ab914` (lane-B `bd6cb5ad`) | **APPROVED** with T4-G1 hand-off (closed in T4) | `review-panel-s4-t2.md`; `panel-s4-t2-report.md` |
| T3 — pure bounded UTF-8 diff engine | `5d47b36e` | **APPROVED** | `review-panel-s4-t3.md`; `panel-s4-t3-report.md` |
| T4 — loopback bounded diff endpoint | `6ba6efbb` | **APPROVED — 0/0/0**; T4-G1 closed, F1 follow-up recorded | `review-panel-s4-t4.md`; `panel-s4-t4-report.md` |
| T5 — SSR diff control + pane | `4c68d958` + fix `c9081fdd` (T5-F1) | CHANGES REQUIRED (1 Critical T5-G1) → **APPROVED** after T5-F1 | `review-panel-s4-t5.md`, `review-panel-s4-t5f1.md`; `panel-s4-t5*.md` |
| T6 — fetch, stale guard, focus | `363ae66f` | **APPROVED — 0/0/2 Low/2 Info**, wiring-coverage obligation carried to T7 | `review-panel-s4-t6.md`; `panel-s4-t6-report.md` |
| T7 — ninth preset + real-browser / layout gates | `e4d62014` | **APPROVED — 0 Critical / 1 Important / 2 Low / 3 Info** (Important = coverage-honesty limitation, non-blocking) | `review-panel-s4-t7.md`; `panel-s4-t7-report.md` |

All seven tasks are APPROVED with no blocking finding at the gate head. The T7 Important item and every Low/Informational obligation are recorded below in this note rather than reopened as code changes.

## Review Focus lines (pinning test + exact command + evidence)

1. **Two work sessions write the same path** — each diff shows only that session's before/after; asking with the other session's id yields `no_baseline` and zero bytes. Pinned by T2 `a_baseline_is_keyed_to_the_writing_work_session` and T4 `a_diff_request_for_another_session_returns_no_baseline_and_no_bytes` (`capabilities/files.rs:1595`, `http.rs:6899`). Command: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 <test_name>`; evidence `step1-check-sh-final.log`, `panel-s4-t2-report.md`, `panel-s4-t4-report.md`.
2. **Binary / over-cap / first write** — `not_text` / `truncated` / `new_file` wording, never a fabricated diff or raw byte dump. Pinned by T3 `a_non_utf8_pair_is_refused_without_leaking_bytes` and T4 `an_over_cap_diff_is_truncated_and_says_so` (`files_baseline.rs:368`, `http.rs:6870`). Same command form as line 1; evidence `step1-check-sh-final.log`, `panel-s4-t3-report.md`, `panel-s4-t4-report.md`.
3. **Fresh store after restart** — "no baseline for this boot", not an empty "no changes" success. Pinned by T1 `a_fresh_store_has_no_baseline` and T4 `a_diff_without_a_baseline_is_an_honest_refusal` (`files_baseline.rs:345`, `http.rs:6879`). Same command form; evidence `step1-check-sh-final.log`, `panel-s4-t1-report.md`, `panel-s4-t4-report.md`.
4. **Refused write creates no baseline** — a later diff cannot claim a change that never happened. Pinned by T2 `a_refused_write_records_no_baseline` (`capabilities/files.rs:1677`). Same command form; evidence `step1-check-sh-final.log`, `panel-s4-t2-report.md`.
5. **In-flight session/tab switch or close** — stale result never paints, focus returns to its button, 390 px has no horizontal overflow. Pinned by T6 `a_stale_diff_response_is_ignored_after_a_session_or_tab_change` (`scripts/panel-workspace.test.mjs:1932`) and T7 `panel-workspace-browser` at 390/1280/1440. Commands: `node --test --test-concurrency=1 scripts/*.test.mjs` (Step 2 log `step2-chain.log`); `SUMMRISE_DEVICE_UI_OUT=/tmp/panel-stage-4-final PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 -- --ignored device_ui_browser_acceptance` (Step 3 log `step3-chrome.log`); evidence `results.json` + open-pane screenshots under `/tmp/panel-stage-4-final/`, `panel-s4-t7-report.md`.

## Bounded-evidence table

| Bound | Exact value / code | Pinning assertion |
|---|---|---|
| Baseline bytes per write | `BASELINE_MAX_BYTES = 64 * 1024` — `device/device/src/files_baseline.rs:18` | `http.rs:6553` (`PREVIEW_MAX_BYTES` 64 KiB), `capabilities/files.rs:1718` |
| Baseline entries per boot | `BASELINE_MAX_PATHS = 32` — `files_baseline.rs:22` (insertion-ordered eviction `:91`) | boot store tests in `files_baseline.rs` |
| Diff engine LCS ceiling | `LCS_MAX_CELLS = 256 * 256` — `files_baseline.rs:142` | non-UTF-8 pair refuses without leaking bytes `:368-457` |
| Preview read window | `PREVIEW_MAX_BYTES = 64 * 1024` — `http.rs:1120` | `:6553`, `:6632-6646` (honest `truncated`) |
| Diff line budget | `DIFF_MAX_LINES = 200` — `http.rs:1244` | `:6870` (`== 200`), `:6945-6947` (`truncated:true`) |
| Session key (work, not terminal) | `work_session()` derivation at `mcp.rs:1248-1254`; capture `capabilities/files.rs:1352`; lookup key `(session, path)` `http.rs:1343` | T2 namespace assertions; foreign session → `no_baseline` `http.rs:6899-6909` |
| Error-code vocabulary | `no_baseline` `:1346`; `not_text` `:1378`, `:1420`; `files_unavailable` `:1111`, `:1440`; `bad_query` `:1318`, `:1336`; `bad_path` `:1329`, `:1410`; `outside_workspace` `:1415`; `too_large` `:1425`; `not_found` `:1430`; transport `loopback_only` `:1307`, `unauthorized` `:1310` (all `device/device/src/http.rs`) | fixed data-free next-action sentences; no host path / raw byte / line text on the wire |
| Wire flags | `new_file`, `truncated` — `files_baseline.rs:128-129`, projected `panel_file_diff.rs:45/71` | `new_file` first-write `:6974-6985`; truncation `:6945` |

## Documented obligations (recorded, not reopened)

- **The preset registry is NINTH, not eighth.** Plan `:159` says "an eighth semantic preset"; the base already had eight, so T7 registers `panelFileDiff` as the **ninth** ordered key and pins the 9-key set in the same commit (`scripts/device-ui-semantic.mjs:714-724`, `scripts/device-ui-semantic.test.mjs:721-727`). This note uses "ninth" as `review-panel-s4-t7.md:72` requires.
- **`staleDiffIgnored` — four-point coverage honesty.** The real-Chrome observation holds an in-flight diff request, switches, then fulfils (`device-ui-browser.mjs:2329-2342` Session, `:2368-2379` tab, `:2386-2399` `pagehide`). **Only the Session case discriminates the `invalidateDiff()` wiring** (`panel-workspace.js:1362`): there `filesVisible` stays true and `retired` stays false, so only the generation guard can retire the answer. The tab case is also satisfied by `filesVisible = false` (`:1298`) and the `pagehide` case by `retired = true` (`:1471`), so **those two do not independently prove the wiring** and would stay green if their wiring calls were deleted. **`loadFiles` (`:1137`) is not exercised** by the mid-flight sequence. The **primary Task 6 concern is genuinely closed** — the Session handler, the only point with no alternate guard, is proven live. This is the T7 Important item; it is recorded here as a coverage limitation, not a shipped defect.
- **Static layout pages render the diff pane hidden.** All six `/tmp/panel-stage-4-final-pages/*.html` carry `id="file-diff-pane" class="files-diff" hidden` and no `files-diff-button` (no `files.write` row in those fixtures). The `6 pages × 3 widths → 0 failure(s)` result is therefore the **closed-pane** static proof. The **open-pane** no-overflow proof at 390/1280/1440 comes from the real-browser interaction's `assertFilesLayout` / `snapshot()` checks plus the three `panel-file-diff-{390,1280,1440}.png` screenshots; a seventh static page would have required a Rust change, which Task 7 forbids.
- **First Chrome run's `driver.exit=1` honest-retry narrative.** T7's first acceptance run failed only on a stale assertion because the fixture URL carried `?session=machine`, which pins `opsSession` at boot and makes the `change` handler return early (`panel-workspace.js:1359`). The fixture URL was corrected (no assertion deleted, relaxed, skipped or given a retry/threshold) and the rerun was green. The failed run's evidence directory was **replaced** by the fresh one, so this narrative rests on `panel-s4-t7-report.md:83` plus the committed code, **not on a preserved `driver.exit=1` artifact**.
- **Privacy ruling.** The semantic tree's `excludedTags` includes `pre` (`scripts/device-ui-semantic.mjs:73`), so the diff `<pre>` contributes no content to fixtures; `filesDiffObservation` records only pane state (counts/lengths/state) and its test pins that `secret diff body` never enters an observation (`device-ui-browser.test.mjs:483`). No diff line, host path or captured byte appears in any fixture or observation. This mirrors the Stage 3 preview privacy ruling (`PANEL-STAGE3-CLOSURE.md:34,65`).
- **T4 follow-up F1.** `device/core/src/files_baseline.rs:12` still carries the module-level `#![allow(dead_code)]` although every item now has a production consumer. Harmless, outside T4's scope; recorded for closeout, not reopened.
- **T5-F1 Low L2.** Baseline capture keys on the raw `arguments.path` (`capabilities/files.rs:1351-1357`) while the button/endpoint use the normalized path (`http.rs:1334`); an odd spelling yields an honest `no_baseline` (a missing diff, never a wrong one). Fix belongs at the capture seam; recorded for a later task, not reopened here.

## Gate evidence (fresh, serialized)

All four Task 8 commands ran fresh on `e4d62014` and passed, serialized with the guards below. Durable logs are under `/home/zss/summrise-product/.superpowers/sdd/evidence/panel-stage-4/`.

| Step | Exact command | Exit | Key evidence |
|---|---|---:|---|
| 1 | `PATH=/home/zss/.cargo/bin:$PATH scripts/check.sh` | **0** | 13/13 steps exit 0 (5 cargo + 8 shell/node); 52 `test result: ok`, 0 `FAILED`, **2,302** tests summed; device bin suite `1072 passed / 0 failed / 2 ignored`; final line `check: every command passed` — `step1-check-sh-final.log` |
| 2 | `node scripts/check-activity-contract.mjs && node --test --test-concurrency=1 scripts/*.test.mjs && (cd device/console/web && npm run typecheck && npm test)` | **0** | `activity contract: 11 fixtures, 13 tool verbs, and production imports passed`; Node `tests 262 / pass 262 / fail 0`; `tsc --noEmit` clean; console `Test Files 89 passed (89)`, `Tests 1865 passed (1865)` — `step2-chain.log` |
| 3 | `SUMMRISE_DEVICE_UI_OUT=/tmp/panel-stage-4-final PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 -- --ignored device_ui_browser_acceptance` | **0** | cargo `test result: ok. 1 passed; 0 failed; 0 ignored; 1073 filtered out; finished in 102.72s`; `driver.exit=0`, `status:"pass"`, 66 cases / 37 interactions; `panel-workspace-browser`: `controlledFixture:false`, `realBrowser:true`, `distinctCastFrames:2`, two distinct SHA-256 cast frames (`f9561b4c96b6…` / `113b502851df4…`), `pageChangedBetweenFrames:true`; `panel-workspace-files-diff`: all five required observations true plus `sessionSwitchRetiredStale`, `tabSwitchRetiredStale`, `pagehideRetiredStale` true, `semanticFailures:0`, `diffRequests:5`; three open-pane screenshots at 390/1280/1440 — `/tmp/panel-stage-4-final/device-ui-D6CsbN/results.json`, `step3-chrome.log` |
| 4 | `SUMMRISE_PANEL_DIR=/tmp/panel-stage-4-final-pages PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 -- --ignored render_panel_for_review && CHROME=/usr/bin/google-chrome-stable node scripts/layout-gate.mjs /tmp/panel-stage-4-final-pages 390 1280 1440` | **0** | render `1 passed; 0 failed`; 6 pages; `6 pages x 390/1280/1440 -> 0 failure(s)` — `step4-render-layout.log` |

Serialization discipline: `PATH=/home/zss/.cargo/bin:$PATH`; cargo `-j 2 --offline`, never `--release`; `ps -eo comm | grep -cE '^(cargo|rustc)$'` = 0 before each cargo block (one competing build was waited out); Node `--test-concurrency=1`; fresh output dirs `/tmp/panel-stage-4-final` and `/tmp/panel-stage-4-final-pages`; durable gitignored logs under `/home/zss/summrise-product/.superpowers/sdd/evidence/panel-stage-4/`.

### Honest note on the two earlier `check.sh` attempts

The first two `scripts/check.sh` runs failed **only** in the built-in `device_ui_browser_acceptance` step with `driver.exit=1`, at two different cast-frame waits (`real browser page change did not produce a distinct cast frame`, then `real target A cast frame was not rendered`). Both are timing-dependent Chrome screencast waits (`scripts/device-ui-browser.mjs:3010,3014`, `cdp.until` default 10 s at `:567`), and competing cargo tests from another workstream were active (`impl-runs-t6`); no assertion was loosened and no failure was claimed green. The failed evidence is preserved at `.superpowers/sdd/evidence/panel-stage-4/first-run-chrome-flake/` (`driver.exit=1`, `results.json`, `driver.stdout.log`). After the competing agent paused new cargo launches, the gate re-ran from scratch in a quiet window and passed — see `step1-check-sh-final.log` below. This is an honest retry of a contended Chrome run, not a papered-over failure.

## `unexecuted` (honest)

**Unexecuted:** installed-device acceptance, Windows-native installer/lifecycle paths, canary/Task-8 operator steps, and the hosted/multi-user panel. This is a **real headless Chrome on this build host, not an installed device** — `/usr/bin/google-chrome-stable` run headless on this Linux build host, with `realBrowser:true` and two distinct cast-frame SHA-256s; no report claims real-device acceptance. No push, merge, deploy, device upgrade or canary was performed.

## Items deliberately not reopened (rule 10)

- **No write / undo endpoint.** `GET /api/panel/files/diff` is read-only; the answer carries no write field.
- **No implicit operator-click work session.** Ids are minted only at `txn begin` with `session: None`; a person's own panel clicks stay unattributed (privacy ruling, `PANEL-STAGE3-CLOSURE.md:62`).
- **No hosted panel.** Both new endpoints are loopback + boot-token gated; no network config, deployment or enrollment change.
- **No deploy.** Integration/merge authorization is a separate controller decision; this note records no deploy readiness.
