# Panel Stage 4 — Bounded, Honest File Change Views Implementation Plan

> **STATUS (2026-12-01):** code-complete + APPROVED at `f81aeb1b`; gate PASS; unpushed/unmerged.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Finish the one deferred item of the device-panel product thread that is still locally buildable — give the panel's Files pane a read-only, bounded view of *what an AI file write actually changed*, attributed to the work session that made it, with an honest "no baseline / truncated / not text" state instead of a guess.

**Architecture:** One crate (`summrise-device`) and its panel. A new in-memory, boot-scoped `Baselines` store captures the bounded pre-write bytes at the `files.write` capability seam, keyed by the carried transaction's work session (or `machine` when unattributed). A pure bounded diff engine turns a captured baseline plus current bytes into a capped line list. A new loopback + boot-token `GET /api/panel/files/diff` exposes it with the existing Files error discipline; the SSR panel adds a per-write-row button and a diff pane with the preview's generation guard. No write endpoint, no disk persistence, no contract/version change, no device/operator step.

**Tech Stack:** Rust 2021 (`summrise-device`, `axum`, existing deps only), Maud SSR, the existing `panel-workspace.js`, Node test harnesses (`scripts/panel-workspace.test.mjs`, `scripts/device-ui-semantic.test.mjs`, `scripts/device-ui-browser.mjs`), real `/usr/bin/google-chrome-stable` headless acceptance and `scripts/layout-gate.mjs`.

**Spec:**
- `docs/superpowers/specs/2026-11-28-device-panel-focus-design.md:122,126` — "Files | 文件预览或 diff …", "Files 显示路径、变更摘要和有界预览"; `:176` puts "Files 预览 / diff" in Stage 3's scope.
- `.superpowers/sdd/PANEL-STAGE3-CLOSURE.md:60-62` — Stage 3 shipped the bounded **preview** and explicitly deferred "No file diff / no write endpoint — Stage 3 Files stays read-only"; `:61` names the shared containment resolver and the path-only loopback gate this workstream reuses. That line, not a new idea, is what this plan implements.
- `docs/PRODUCT.md:14-17,51-65` — "a hub that cannot be watched is a remote shell with branding"; pillar 3 is "record and brake", i.e. an operator can see and reverse what the AI did; rule 10 (`:128-129`) means the diff view replaces nothing and adds no write route.
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:8,45-52,58-66` — North Star "正在发生什么、结果是否确定、如何接管"; priority #2 is honest state/audit continuity; hard constraints forbid guessing, reporting unknown as success, and deploy/push/merge.

## Workstream choice and evidence

**Picked: Panel Stage 4 — bounded file diff.** Every other candidate is either already approved or explicitly ruled out: Kiln V1 (`f9864c14`), helper H1 (`2e862365`, Task 8 device acceptance operator-gated), Panel Stage 3 (`6176ce20`), Kiln V1.1 (`ca2e75a6`) and the console local trust boundary (`1eeb704d`) are all code-complete/APPROVED in `.superpowers/sdd/*CLOSURE.md` and the review notes; the canary/Task 8 device steps are a NO-GO that this plan does not touch. The scout's QW1 is a merged-as-separate one-commit fix and QW2 is a ledger ruling with no code. Of the two remaining deferred panel items, "no implicit panel work session for a person's own clicks" is a **ruling with privacy reasoning** (`PANEL-STAGE3-CLOSURE.md:62`), not debt; "no file diff" is the one deferred feature that the spec names, that Stage 3 deliberately left for a next slice, and that is fully verifiable on this Linux host (Rust bin tests + Node + real headless Chrome + layout gate).

- **User value now.** The panel can show a file's first 64 KiB but not what the AI *changed*. For an agent that edits files, the watch/take-over half of the product cannot answer "what did it just do to my file?" — the exact question pillar 3 exists to answer. A bounded before/after view closes that without giving the panel a write capability.
- **Why it is cheap and safe here.** `files.write` already funnels through one `call` arm (`capabilities/files.rs:1275,1297`); the carried transaction's work session is already available at `mcp.rs:1190-1193`; the Files listing/preview already own the containment resolver, loopback + boot-token gate and path-only parser (`http.rs:949,1100,1111-1142`); the panel already has a generation-guarded preview pane (`panel_workspace.rs:794-799`, `panel-workspace.js:85,1130-1150`) to copy. No new dependency, no schema version bump, no new persisted data.
- **Deliberately NOT included:** a write/undo endpoint, at-rest snapshots, implicit sessions for the operator's own clicks, hosted/multi-user panel, canary/Task 8, any push/merge/deploy. Each already has a ruling (Stage 3 closure `:61-63`; loop-goal `:58-66`; rule 10).

## Dependency and execution precondition

Written against `feat/panel-stage3` **code head `6176ce20`** (branch tip `dff703b2` is docs-only), base `0f1b9822`; all seven Stage 3 tasks are APPROVED (`PANEL-STAGE3-CLOSURE.md:17-22,48`). Create a **fresh worktree** `.superpowers/worktrees/panel-stage4`, branch `feat/panel-stage4`, with `superpowers:using-git-worktrees` before Task 1. Do not touch `.superpowers/worktrees/panel-stage3`, any `helper-*`, `console-trust`, `fix/qw1-launch`, `kiln-v11`, or the dirty main worktree. No push, no merge to main, no deploy, no device upgrade, no canary, no remote/host connection.

The host is shared. Before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; use `export PATH=/home/zss/.cargo/bin:$PATH`, `--offline -j 2`, never `--release`; run cargo with `--manifest-path device/Cargo.toml` from the worktree root; run Node with `--test-concurrency=1` (concurrent Chromium launches time out). No file content, token, panel token or command output enters a report or evidence file. Every Windows/device-native case not executed is recorded `unexecuted`, never green. `capabilities/files.rs` has two sequential owners (Tasks 2 and 3 only if the diff engine needs its cap), `http.rs` has two (Tasks 1-wiring and 4), `panel_workspace.rs` one (Task 5), `panel-workspace.js` one (Task 6). Never two writers in one file at once. Every subagent uses `provider=opencode-go-vps`, `model=hy4-flash`, `reasoning_effort=max` (per `V1-CLOSURE-SUMMARY.md:95`); 6 cores / 8 GB, one writer per worktree.

## Global Constraints

- The panel stays **read-only**: the only new route is `GET`; `files.write` keeps its exact bytes/caps/response (`capabilities/files.rs:351,1297-1310`). No undo, no restore, no second root.
- Baselines live only in process memory for this boot, never on disk, never in an audit row, error sentence, log or report. Caps: 64 KiB per baseline, 32 paths (`BASELINE_MAX_BYTES`, `BASELINE_MAX_PATHS`); oldest evicted first. A device restart means **no baseline**, never an invented previous version.
- Attribution is recorded, never guessed: a baseline's key is `(work session id from the carried txn, normalized path)`, or `(machine, path)` when the write had no work session. A request asking for a different `session` value gets the same `no_baseline` answer as one with no entry — no bytes, no hint of another session's content. No time-window or text inference (spec `:114`, loop-goal `:62`).
- The diff answer is bounded and honest: 64 KiB per side, at most 200 rendered lines, `truncated: true` when either cap cuts; UTF-8 only; a binary or absent baseline is a typed refusal with a next-action sentence, not an empty diff. No host path, file name, secret or raw byte appears in any sentence.
- New endpoint gates are the preview's: loopback peer, this boot's panel token, `path` and `session` only; a `root` selector or any extra query key is refused rather than ignored. Existing Files/ops/workspace endpoints and the Activity Contract `schema_version` are unchanged; no fixture is silently reclassified.
- No `#[ignore]` without a runner. No push, merge, deploy, device upgrade, canary or Task 8 operator step. Every Windows/device-native item stays `unexecuted`.

## Review Focus

These five inputs are what the spec implies but the Stage 3 happy path never exercised. Each line names the task whose tests pin it.

- Two work sessions write the same path → each diff shows only that session's before/after; asking with the other session's id yields `no_baseline` and zero bytes → Task 2 `a_baseline_is_keyed_to_the_writing_work_session`, Task 4 `a_diff_request_for_another_session_returns_no_baseline_and_no_bytes`.
- A binary file, a file larger than the cap, or a file written for the first time → `not_text` / `truncated` / `new_file` wording, never a fabricated diff or a raw byte dump → Task 3 `a_non_utf8_pair_is_refused_without_leaking_bytes`, Task 4 `an_over_cap_diff_is_truncated_and_says_so`.
- A device restart (a fresh store) → the diff says "no baseline for this boot", not an empty "no changes" success → Task 1 `a_fresh_store_has_no_baseline`, Task 4 `a_diff_without_a_baseline_is_an_honest_refusal`.
- A refused write (missing parent / over cap) must not create a baseline, so a later diff cannot claim a change that never happened → Task 2 `a_refused_write_records_no_baseline`.
- Tab/session switch while a diff request is in flight, or closing the pane → the stale result never paints, focus returns to its button, and 390 px has no horizontal overflow → Task 6 `a_stale_diff_response_is_ignored_after_a_session_or_tab_change`, Task 7 `panel-workspace-browser` at 390/1280/1440.

---

### Task 1: Boot-scoped bounded baseline store

**Files:**
- Create: `device/device/src/files_baseline.rs`
- Modify: `device/device/src/main.rs` (one `mod files_baseline;` declaration next to the other `mod` items)
- Test: inline `#[cfg(test)] mod tests` in the new file

**Interfaces:**
- Consumes: nothing from earlier tasks.
- Produces: `pub(crate) struct Baselines` with `pub(crate) fn new() -> Self`, `pub(crate) fn capture(&self, session: &str, path: &str, bytes: &[u8], existed: bool, truncated: bool)`, `pub(crate) fn get(&self, session: &str, path: &str) -> Option<Baseline>`; `pub(crate) struct Baseline { pub bytes: Vec<u8>, pub existed: bool, pub truncated: bool }` (cloneable); constants `pub(crate) const BASELINE_MAX_BYTES: usize = 64 * 1024;` and `pub(crate) const BASELINE_MAX_PATHS: usize = 32;`. Keys are `(String, String)` in that order — session first so a lookup cannot accidentally cross sessions. Internals are a mutex-protected map; eviction is insertion-order FIFO and is deterministic in tests. No global/`OnceLock` state, so a new `Baselines` instance models a new boot.

- [ ] **Step 1: Write the failing tests.** In `files_baseline.rs` add `a_capture_is_keyed_by_session_and_path` (capture `w-a`/`note.txt` = `old`, `w-b`/`note.txt` = `other`; assert each `get` returns its own bytes and `existed`/`truncated` flags), `the_oldest_baseline_is_evicted_at_the_cap` (capture 33 paths, assert the first is gone and paths 2..33 remain), and `a_fresh_store_has_no_baseline` (a second `Baselines::new()` returns `None` for a key captured in the first).
- [ ] **Step 2: Run to verify RED.** `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 files_baseline` → compile FAIL (module/type absent).
- [ ] **Step 3: Implement.** Define the struct/constants/accessors above. `capture` stores at most `BASELINE_MAX_BYTES` bytes and sets `truncated` when it cut; it never reads a file, never logs, and exposes no path in `Debug` output used by error text. On eviction remove the oldest insertion. No new dependency.
- [ ] **Step 4: Run GREEN.** Same command → 3 passed. Then the whole bin test target `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` → all pass.
- [ ] **Step 5: Commit.** `git add device/device/src/files_baseline.rs device/device/src/main.rs && git commit -m "feat(panel): add a boot-scoped bounded file baseline store"`.

### Task 2: Capture the pre-write baseline at the `files.write` seam

**Files:**
- Modify: `device/device/src/capabilities/mod.rs:33` (`Ctx`), `device/device/src/mcp.rs:1190-1193,1549` (session derivation + `invoke` signature), `device/device/src/http.rs:3322` (the second `Ctx` construction), `device/device/src/capabilities/files.rs:1275,1297-1310` (`call`'s `files.write` arm)
- Test: inline tests in `device/device/src/capabilities/files.rs` near `a_write_then_a_read_then_a_list_round_trips` (`:494`)
- Modify: `device/device/src/mcp.rs:304-330` (`DeviceServer` gets one `Arc<Baselines>`, a `with_baselines` builder, and `service_with_terminal` takes the shared `Arc` as one more argument); `device/device/src/http.rs:124-190` (`router_with_browser` creates the one `Arc<Baselines>` and passes a clone to both `AppState` and `service_with_terminal`)

**Interfaces:**
- Consumes: `Baselines`, `BASELINE_MAX_BYTES`, `Baseline` (Task 1), `Ctx.session` (`capabilities/mod.rs:33`, currently the terminal session), `txn.work_session()` (`device/core/src/txn.rs:300-303`).
- Produces: `Ctx.work_session: Option<String>` — the carried transaction's **work** session, distinct from `Ctx.session`; `Ctx.baselines: &'a Baselines` — the one boot-scoped store, set from `DeviceServer.baselines` at `mcp.rs:1561` and from `AppState.baselines` at `http.rs:3322`. `invoke` takes `work_session` as a fifth argument and derives it at `mcp.rs:1190-1193` from `self.txns.get(id).and_then(|t| t.work_session())`; `files::call`'s write arm, **before** calling `write`, reads the current bytes with `read(root, rel, BASELINE_MAX_BYTES)` (a `NotFound` means `existed: false`) and calls `ctx.baselines.capture(work_session.as_deref().unwrap_or("machine"), &arguments.path, &bytes, existed, truncated)`. A refused/invalid write captures nothing. The write's returned JSON (`{"path","bytes"}`) is unchanged.

- [ ] **Step 1: Write the failing tests.** Add `a_successful_write_records_the_pre_write_bytes_under_its_work_session` (write `old`, then write `new` with `work_session = Some("work-boot-1")`; get baselines for `work-boot-1`/path → bytes `old`, `existed: true`; a `files.read` still returns `new`), `an_unattributed_write_is_keyed_to_machine` (same with `None` → `machine`), and `a_refused_write_records_no_baseline` (missing parent → `ToolError::Refused`, no entry for either key).
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 a_successful_write_records` → compile FAIL (no `Ctx.work_session` / no baselines in Ctx).
- [ ] **Step 3: Implement.** Add the `work_session` field and thread it through the two `Ctx` constructors and `invoke`. In the write arm, capture before replace; a pre-read that fails for a reason other than `NotFound` is ignored (a baseline is an aid, never a new refusal reason for the write). Keep every other capability arm byte-identical.
- [ ] **Step 4: Run GREEN.** Focused command → 3 passed. Then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 capabilities::files` → all file tests pass, then the full bin target.
- [ ] **Step 5: Commit.** `git add device/device/src/capabilities/mod.rs device/device/src/mcp.rs device/device/src/http.rs device/device/src/capabilities/files.rs device/device/src/main.rs && git commit -m "feat(panel): capture bounded pre-write file baselines per work session"`.

### Task 3: Pure bounded UTF-8 diff engine

**Files:**
- Modify: `device/device/src/files_baseline.rs` (same file, second owner after Task 1's commit)
- Test: inline tests in the same file

**Interfaces:**
- Consumes: `Baseline` (Task 1), plain byte slices — no filesystem, no `Ctx`, no session.
- Produces: `pub(crate) enum DiffLineKind { Context, Added, Removed }`, `pub(crate) struct DiffLine { pub kind: DiffLineKind, pub text: String }`, `pub(crate) struct Diff { pub lines: Vec<DiffLine>, pub truncated: bool, pub new_file: bool }`, `pub(crate) enum DiffError { NotText }`, and `pub(crate) fn diff_text(before: Option<&Baseline>, after: &[u8], max_lines: usize) -> Result<Diff, DiffError>`. Line-oriented: compare UTF-8 text lines in order (a bounded, dependency-free LCS over lines; equal prefixes/suffixes trimmed first so the common case is linear); `None` before means `new_file: true` with all `Added` lines. `truncated` is true when input bytes or `max_lines` cut the result; a `NotText` error carries no data and no path. The engine never decides policy caps — the caller passes `max_lines`.

- [ ] **Step 1: Write the failing tests.** Add `a_small_change_shows_only_added_and_removed_lines`, `an_identical_pair_has_no_changed_lines`, `a_non_utf8_pair_is_refused_without_leaking_bytes` (assert the error is `NotText` and that no byte from the fixture survives), `an_over_cap_diff_is_truncated_and_says_so` (201+ lines with `max_lines: 200`), `a_first_write_is_a_new_file_with_all_lines_added`.
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 diff_text` → compile FAIL (symbols absent).
- [ ] **Step 3: Implement.** Add the types and `diff_text`; decode with `std::str::from_utf8` (no lossy conversion — invalid UTF-8 refuses); cap lines before building `Diff`; no new dependency.
- [ ] **Step 4: Run GREEN.** Focused → 5 passed; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 files_baseline` → all store + diff tests pass.
- [ ] **Step 5: Commit.** `git add device/device/src/files_baseline.rs && git commit -m "feat(panel): add a bounded UTF-8 diff engine for file baselines"`.

### Task 4: Loopback diff endpoint

**Files:**
- Modify: `device/device/src/http.rs:238` (route), `:460-505` (`AppState`) , `:949` (query parser), `:1111-1160` (handler beside the preview), `:176-190` (router state construction)
- Create: `device/device/src/panel_file_diff.rs` (wire shape + projection only)
- Test: inline tests in `device/device/src/http.rs` beside the preview tests at `:6278-6420`

**Interfaces:**
- Consumes: `AppState.baselines: Arc<Baselines>` (one per boot, created with the router), `panel_files_query` (`http.rs:949`), `files::read` (`capabilities/files.rs:284`), `diff_text`/`Diff`/`DiffError` (Task 3), `PREVIEW_MAX_BYTES` (`http.rs:1100`), `error_response` + `panel_authorized` (existing gates).
- Produces: `GET /api/panel/files/diff?path=<rel>&session=<id|machine>` → `FileDiffView { schema_version: 1, path: String, session: String, baseline: "available"|"none", new_file: bool, truncated: bool, lines: Vec<DiffLineView> }` where `DiffLineView { kind: "context"|"added"|"removed", text: String }`. Error codes are the preview vocabulary plus `no_baseline` (404) and `not_text` (400); every refusal has a next-action sentence and zero diff bytes. The `session` query is mandatory and must be a bounded printable id or the literal `machine`; a mismatched session is answered exactly as a missing baseline. `root` or any unknown key is refused by the reused path parser.

- [ ] **Step 1: Write the failing tests.** Add `a_diff_request_for_another_session_returns_no_baseline_and_no_bytes` (capture under `w-a`, request with `w-b` → 404 `no_baseline`, body has no line text and no path from the fixture), `an_over_cap_diff_is_truncated_and_says_so`, `a_diff_without_a_baseline_is_an_honest_refusal` (fresh store → `no_baseline`, not an empty success), `the_diff_route_requires_loopback_and_the_panel_token` (non-loopback peer 403 `loopback_only`; missing token 403 `unauthorized`), and `a_root_selector_is_refused`.
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 panel_files_diff_api` → compile FAIL (route/type absent).
- [ ] **Step 3: Implement.** Add `AppState.baselines`, build it once in `router_with_browser`'s `AppState` literal, add the route pointing at a handler named `panel_files_diff_api` beside `panel_files_preview_api` (`http.rs:1111`), and put the response types in `panel_file_diff.rs`. Reuse the containment check by reading through `files::read(&app.files_root, Path::new(&path), PREVIEW_MAX_BYTES)`; never echo a host path or a raw byte in an error.
- [ ] **Step 4: Run GREEN.** Focused → 5 passed; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 panel_files` → preview and diff suites both green; then the full bin target.
- [ ] **Step 5: Commit.** `git add device/device/src/http.rs device/device/src/panel_file_diff.rs device/device/src/main.rs && git commit -m "feat(panel): add a loopback bounded file diff endpoint"`.

### Task 5: SSR Files pane gets a diff control and pane

**Files:**
- Modify: `device/device/src/panel_workspace.rs:405-415` (CSS), `:777-800` (Files view markup), `:941-970` (`terminal_session` tests area for selector tests)
- Test: inline tests in `device/device/src/panel_workspace.rs` near `:1947-1958`

**Interfaces:**
- Consumes: workspace events already carry `event.tool` and `event.session` (`activity_contract.rs:185,708`); no contract change. The endpoint from Task 4 is called only by JS (Task 6).
- Produces: for each row with `tool == "files.write"` in the selected session, a `button id="file-diff" class="files-diff-button" data-path=<normalized rel> data-session=<row session>` labelled "Show what changed"; one shared `<pre id="file-diff-text" class="files-diff-text">` inside `<section id="file-diff-pane" class="files-diff" hidden>` with `<p id="file-diff-status" role="status" aria-live="polite" data-state="loading">` and `<button id="file-diff-close">Close diff</button>`. Same `.files-preview*` box model, no second ids per row, no `getElementById("file-diff")` in JS (it selects by `data-path`). Hidden until a successful fetch paints it.

- [ ] **Step 1: Write the failing tests.** Add SSR tests that render a fixture with one `files.write` row and one `files.read` row: assert exactly one `data-path` diff button names the write row, none names the read row, the pane/status/close ids exist and are `hidden` initially, and the diff `<pre>` is empty. Add a CSS assertion that `.files-diff` is in the same no-overflow rule set as `.files-preview`.
- [ ] **Step 2: Run to verify RED.** `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 panel_workspace` → FAIL on missing markup.
- [ ] **Step 3: Implement.** Add the conditional button and shared pane in the Files view, plus CSS reusing preview tokens. Do not write any fetch JS here.
- [ ] **Step 4: Run GREEN.** Focused → PASS; then `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 panel_workspace` → all panel tests pass.
- [ ] **Step 5: Commit.** `git add device/device/src/panel_workspace.rs && git commit -m "feat(panel): render a bounded file diff control on write rows"`.

### Task 6: Diff fetch, stale-generation guard and focus

**Files:**
- Modify: `device/device/assets/panel-workspace.js:56-59,85,1130-1150,1177-1180,1331-1333` (state, fetch, invalidation)
- Test: `scripts/panel-workspace.test.mjs`, `scripts/device-ui-browser.test.mjs`

**Interfaces:**
- Consumes: markup ids from Task 5, `panel token` header and encoded `path` pattern from the preview fetch (`panel-workspace.js:1046`), `filesGeneration` (`:85`) shared with preview/listing.
- Produces: `fetchDiff(path, session)` fetches `/api/panel/files/diff?path=<encoded>&session=<encoded>` with the boot token; a generation counter `diffGeneration` increments on tab change, session change and `pagehide` alongside `filesGeneration`; a response whose generation is stale is discarded without touching the pane. `no_baseline` and `not_text` show their own sentence and keep the last good diff; `truncated` appends "first 200 diff lines only"; a successful paint unhides the pane; closing hides it and returns focus to the originating button. Diff line text is inserted as `textContent`, never `innerHTML`.

- [ ] **Step 1: Write the failing tests.** Add `a_stale_diff_response_is_ignored_after_a_session_or_tab_change` (two fetches, switch session before the first resolves — assert the pane shows only the second result), plus tests for token header + encoded path, each honest state sentence, focus return, and that no diff text is inserted as HTML.
- [ ] **Step 2: Run to verify RED.** `node --test --test-concurrency=1 scripts/panel-workspace.test.mjs scripts/device-ui-browser.test.mjs` → FAIL on missing behavior.
- [ ] **Step 3: Implement.** Add `diffGeneration` and the fetch/state machine; reuse the preview's invalidation points so the two panes can never disagree about the current session. No new global, no retry.
- [ ] **Step 4: Run GREEN.** Same command → PASS; then `node --test --test-concurrency=1 scripts/*.test.mjs` and `node scripts/check-activity-contract.mjs` → all pass (no fixture weakened).
- [ ] **Step 5: Commit.** `git add device/device/assets/panel-workspace.js scripts/panel-workspace.test.mjs scripts/device-ui-browser.test.mjs && git commit -m "feat(panel): fetch and guard bounded file diffs in the Files pane"`.

### Task 7: Semantic preset and real-browser / layout gates

**Files:**
- Modify: `scripts/device-ui-semantic.mjs:623-704` (add `panelFileDiffExpectation` and register it in the ordered preset map), `scripts/device-ui-browser.mjs` (capture the new pane's role/name and honest states without diff content)
- Test: the exact commands in Steps 2-4 below; no new production code.

**Interfaces:**
- Consumes: Task 5 markup and Task 6 behavior.
- Produces: an eighth semantic preset named `panelFileDiff` with roles/names for the button, status, close and diff `<pre>` but **no file content** in the fixture; the real-Chrome acceptance result includes `diffButtonOnWriteRowOnly`, `staleDiffIgnored`, `noBaselineHonest`, `focusRestored`, `authenticatedBoundedRequests` observations; layout gate still `0 failure(s)` at 390/1280/1440.

- [ ] **Step 1: Extend the preset registry.** Add the expectation and register it, then assert the ordered key set in the registry test — the same six→eight drift that Stage 3 hit (`PANEL-STAGE3-CLOSURE.md:50-55`) must be caught here in the same commit, not by a later gate repair.
- [ ] **Step 2: Run contract/JS gate.** `node scripts/check-activity-contract.mjs && node --test --test-concurrency=1 scripts/*.test.mjs && (cd device/console/web && npm run typecheck && npm test)` → exit 0; expected `activity contract: 11 fixtures`, `tests 254+/pass 254+/fail 0`, console tests pass.
- [ ] **Step 3: Run real Chrome.** `SUMMRISE_DEVICE_UI_OUT=/tmp/panel-stage-4-chrome PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 -- --ignored device_ui_browser_acceptance` → `driver.exit=0`, status `pass`, `realBrowser:true`, distinct cast frames; the new observations all true. If Chrome cannot run, record `unexecuted` — never claim green.
- [ ] **Step 4: Run render + layout.** `SUMMRISE_PANEL_DIR=/tmp/panel-stage-4-pages PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 -- --ignored render_panel_for_review && CHROME=/usr/bin/google-chrome-stable node scripts/layout-gate.mjs /tmp/panel-stage-4-pages 390 1280 1440` → 6 pages × 3 widths, `0 failure(s)`.
- [ ] **Step 5: Commit.** `git add scripts/device-ui-semantic.mjs scripts/device-ui-browser.mjs && git commit -m "test(panel): cover the bounded file diff in semantic and browser gates"`.

### Task 8: Whole-branch gate and review note

**Files:**
- Modify: `docs/superpowers/reviews/2026-12-03-panel-stage-4.md` (create, committed)
- No production code here; a production fix found by the gate returns to its owning task.

**Interfaces:**
- Consumes: Tasks 1–7 behaviors and evidence paths.
- Produces: one audit line per Review Focus item (pinning test + command + evidence path), a seven-task status table with commits and verdicts, a bounded-evidence table (caps, session keys, error codes), one explicit `unexecuted` line for installed-device/Windows-native/canary/hosted, and a short list of items deliberately not reopened (no write route, no implicit session, no hosted panel, no deploy) per rule 10.

- [ ] **Step 1: Run the full gate serially.** From the worktree root, with the cargo/rustc guard satisfied before each block: `PATH=/home/zss/.cargo/bin:$PATH scripts/check.sh`; expect every CI-derived step exit 0 (the same 13 steps Stage 3 recorded, `PANEL-STAGE3-CLOSURE.md:38`), 0 `FAILED`. Record the log under the gitignored SDD evidence dir.
- [ ] **Step 2: Re-run the cheap chains.** `node scripts/check-activity-contract.mjs && node --test --test-concurrency=1 scripts/*.test.mjs && (cd device/console/web && npm run typecheck && npm test)` → exit 0; assert the contract fixture count is still 11 and no assertion was relaxed.
- [ ] **Step 3: Write the review note.** One line per Review Focus item, the full task table, the `unexecuted` line, and the explicit statement that the Chrome result is a *real headless binary on this build host*, not an installed device, and that no push/merge/deploy was performed.
- [ ] **Step 4: Commit.** `git add docs/superpowers/reviews/2026-12-03-panel-stage-4.md && git commit -m "docs(panel): record Stage 4 bounded diff gate evidence"`.

---

## Task Ordering and Dependencies

| Task | Depends on | Parallel-safe lane | Reason |
| --- | --- | --- | --- |
| 1 | fresh worktree from `6176ce20` | A (`files_baseline.rs`) | Pure logic, no product surface; defines every cap and key shape. |
| 2 | 1 | A (`files.rs` + `Ctx`/`mcp.rs`/`http.rs`) | Needs the store; the only write-path owner. Touches `http.rs` once for `Ctx`. |
| 3 | 1 | B (`files_baseline.rs`, second owner) | Follows Task 1's commit in lane A's file; can start once Task 1 is committed and Task 2 has moved on to `files.rs`. |
| 4 | 2, 3 | C (`http.rs` + `panel_file_diff.rs`) | Needs `AppState.baselines` from Task 2 and `diff_text` from Task 3; sole owner of the route. |
| 5 | — | D (`panel_workspace.rs`) | SSR is independent of the endpoint; can start immediately in its own worktree. |
| 6 | 4, 5 | E (`panel-workspace.js` + Node tests) | Needs the wire response and the markup ids. |
| 7 | 6 | F (semantic/browser scripts) | Needs the final JS; the cheap chained gates run first, then the serialized real-Chrome and layout gates. |
| 8 | 1–7 | merge gate | Sole owner of the review note; serializes all heavy commands. |

**Dispatch now: Task 1 alone, one writer.** It is the only task with no dependency, it fixes the caps/key shape every later task quotes, and it is verifiable with one small Rust bin test filter. After it is reviewed, Tasks 2 (lane A) and 5 (lane D) may start in separate worktrees; Task 3 follows Task 1 in lane A once Task 2 has left `files_baseline.rs`, and Task 4 waits for both. No dependency or `Cargo.toml` change is expected, so no `device/Cargo.lock` resolution. Each task has its own RED→GREEN evidence and commit, so a reviewer can reject one without disturbing its neighbours.

## Known Risks

1. **Attribution leak across sessions.** Baselines are keyed by the carried transaction's **work session**, a different value from `Ctx.session` (the terminal session, `txn.rs:295-303`); the `mcp.rs:1190-1193` derivation must use `work_session()`, not `session()`. A wrong key lets one work session see another's pre-write bytes. Mitigation: Task 2 pins exact key assertions for both namespaces; Task 4 refuses a foreign `?session=` with `no_baseline` and zero bytes; Review Focus line 1 is audited in the final note. If the work session cannot be obtained without changing authorization behavior, stop and park the diff rather than keying by terminal session or path alone.
2. **At-rest / in-report content leak.** A baseline is file content in memory; it must never reach disk, an audit row, an error sentence or an evidence file. Mitigation: the store is process-local and bounded (64 KiB × 32), `NotText` and refusals carry no bytes, the diff is inserted with `textContent`, and the semantic fixtures expose roles/names but no content (Task 7), mirroring Stage 3's preview privacy ruling (`PANEL-STAGE3-CLOSURE.md:34,65`).
3. **In-flight/stale UI and preset drift.** A diff response arriving after a session/tab switch would paint another session's change, and a new semantic preset is exactly what made Stage 3's first whole-branch gate fail (`PANEL-STAGE3-CLOSURE.md:50-55`). Mitigation: Task 6 shares `filesGeneration` invalidation and asserts stale-discard; Task 7 updates the ordered preset registry in the same commit as the new expectation rather than repairing it in a gate round.
4. **Unmerged base / branch overlap.** The base is an APPROVED but unpushed/unmerged branch; `main` is dirty with unrelated helper/QW1 WIP and must not be touched. Mitigation: fresh worktree from `6176ce20`, no `Cargo.toml` change, one writer per file, and no merge/push/deploy anywhere in this plan.
5. **Honesty about what is proven.** The Chrome result is a real headless browser on this build host, not an installed Windows desktop; no device upgrade, Windows-native path or canary is exercised. Mitigation: Task 8's note records those cases `unexecuted` and makes no deploy-readiness claim, matching the four completed closeouts.
