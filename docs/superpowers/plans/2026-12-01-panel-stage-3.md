# Panel Stage 3 — Stable Work Sessions and Non-Terminal Views Implementation Plan

> **STATUS (2026-12-01):** code-complete + APPROVED at `6176ce20`; gate PASS; unpushed/unmerged.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give browser/files-only AI work a stable, non-guessed `work_session_id`, and complete the panel's Stage 3 surfaces: bounded Files preview plus honest light views for Runs, Forward, Monitor, Screen and State.

**Architecture:** The device mints a work-session id when a transaction begins with no Terminal session; the id travels in `Txn` → `TxnFact` → Activity Contract V1 `TxnFactV1` → workspace projection, so attribution is proven by a record rather than inferred from text or time. One new loopback panel endpoint serves a filtered "Operations" view from the same workspace projection; one new loopback endpoint serves a byte-bounded UTF-8 Files preview from the existing sandboxed Files capability. The server-rendered panel adds two live tabs and a per-file Preview action; all realtime reads stay loopback + this boot's panel token.

**Tech Stack:** Rust 2021 (`summrise-core`, `summrise-device`, axum, maud, serde/serde_json, cap-std), Activity Contract V1 JSON schemas/fixtures, TypeScript parity in `device/console/web`, Node `node:test` harnesses, real Chrome UI gate via `scripts/device-ui-browser.mjs`.

**Spec:** `docs/superpowers/specs/2026-11-28-device-panel-focus-design.md` (especially `:114`, `:118-126`, `:174-178`, `:182-193`, `:201-202`).

**Dependency:** This plan is written against `feat/device-panel-ai-workspace` @ `0f1b9822` (or its integrated descendant), **not** current dirty `main`. Integration order from the scout: stack the panel branch first, then Kiln (only `device/Cargo.lock` overlaps), then one full gate run. Create a fresh worktree with `superpowers:using-git-worktrees` when execution starts; do not touch the integration worktree busy with the Kiln fix loop. No deployment, no device upgrade, no merge to main.

## Global Constraints

- Session attribution is never guessed from a time window, token, command text or URL. A browser/files call is attributed only through its transaction's recorded session id; otherwise it stays in **Machine work**.
- Work-session id wire spelling is exactly `work-<boot_nonce>-<counter>`: `boot_nonce()` from `device/device/src/txns.rs` (six lowercase hex, OS random at process start) and the registry's `next_id`. It is minted only after admission and purpose validation, only for a transaction whose `session` is `None`, and never reused. `session-<n>` (Terminal) and `work-<boot>-<n>` are disjoint namespaces; `?session=<work id>` is explicit selection, never a fallback.
- V1 adds **no new MCP tool argument** and no `--session` spoofing path: the id is minted by the device at transaction begin and exposed through the panel's workspace contract. Historical audit rows and transactions without the new optional field remain exactly as they are; no historical machine work is reclassified.
- Activity Contract V1 stays additive: `schema_version` remains `1`; `TxnFactV1.work_session` is optional in Rust/JSON/TS (`#[serde(default)]`, not in JSON `required`), and no existing field or wire key is renamed, removed or tightened. Rust, `workspace.schema.json`, `README.md` and `device/console/web/src/activityContract.ts` move in the same commit.
- Only one transaction's work session is live per holder slot; two distinct device-scope transactions must produce two distinct ids. Panel manual controls with no transaction remain Machine work — no implicit work session is minted for a person's own clicks.
- `/api/panel/ops` and `/api/panel/files/preview` are loopback-only (peer check) and require this boot's panel token in `x-summrise-panel`; unknown parameters are refused, not ignored. The token appears only in panel HTML, never in an API body, log or error.
- Files preview reads **only** the configured `files_root`: relative UTF-8 paths, cap `64 * 1024` bytes, first-bytes window with `truncated: true`, UTF-8 only, bytes/names/host paths/symlink targets never beyond the existing `files::list`/`files::read` refusals. No write endpoint is added.
- Operations view shows at most 50 rows from the already-filtered workspace window; failed, refused, running and unknown results keep their own status and wording. Operation summaries use the exact strings in Task 4 in both `activity_contract.rs` and `scripts/check-activity-contract.mjs`.
- 1440px and 390px layouts keep no horizontal overflow and independent scrolling; Live view and AI activity remain separately readable. Every new button has a stable `id`, accessible name and keyboard reachability; the semantic gate's privacy vocabulary (no `value`, URL, token, terminal text) is unchanged.

## Review Focus

- A wrong-shaped but plausible `work-<boot>-<n>` string sent as `?session=` must report "missing session", never attach another session or fall back to the newest one → Task 3 selector test.
- Two concurrent device-scope transactions (two browser-only workstreams) must keep distinct ids and distinct event lists; a refused begin must mint nothing → Task 1 and Task 2 fixture tests.
- A binary, oversized, symlink-escaping or `..` Files preview request must fail closed with a typed refusal and no host path or byte leak → Task 6 endpoint tests.
- A `screen.capture` refusal, `monitor.probe` failure or `forward.add` refusal must not be rendered as success or as a different session's event → Task 4 and Task 5 tests.
- The new fourth tab and per-file Preview button must not break 390px geometry, focus order or the semantic-tree gate → Task 7 Node + real-Chrome tests.

---

### Task 1: `WorkSessionId` — minting and core transaction contract

**Files:**
- Modify: `device/core/src/txn.rs` (newtype, `Txn` field/accessor, `Txn::open` call sites)
- Modify: `device/device/src/txns.rs` (`begin_locked`, `working_on_work`)
- Test: inline `#[cfg(test)] mod tests` in both files

**Interfaces:**
- Produces: `summrise_core::txn::WorkSessionId` with `WorkSessionId::new(impl Into<String>)`, `as_str(&self) -> &str`, `Display`.
- Produces: `Txn::work_session(&self) -> Option<&WorkSessionId>`; `Txn::open` gains the work id as its 7th argument (all 8 existing call sites updated; `None` keeps today's behavior).
- Produces: `TxnRegistry::working_on_work(&self, id: &WorkSessionId) -> Option<TxnId>` (working device-scope records only).
- Consumes: `TxnRegistry::boot_nonce()` and `self.next_id` already in `device/device/src/txns.rs`.

- [ ] **Step 1: Write failing tests**
  In `device/core/src/txn.rs`: a device-scope `Txn` carries the id passed to `open`, a session-bound `Txn` carries `None`, and `bounds/id` validation refuses an empty id. In `device/device/src/txns.rs`: `begin` with `session: None` mints `work-<boot>-<n>` and increments the same counter as `txn-<boot>-<n>`; `begin` with `Some(session)` mints no work id; a purpose-validation refusal mints no id and consumes no counter; `working_on_work` resolves only working records and is `None` after end.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-core -p summrise-device work_session`
Expected: FAIL (no `WorkSessionId`, no `work_session()`).

- [ ] **Step 3: Implement the newtype, field and mint path**

Add the newtype beside `SessionRef` with the same closed-string discipline. Mint inside `begin_locked` after `inner.check` and the `Txn::open` probe, from `format!("work-{}-{}", self.boot, self.next_id.fetch_add(1, Ordering::Relaxed))`; pass `None` when a session was supplied. `is_device_scope()` and `admits()` keep their current meanings unchanged.

- [ ] **Step 4: Run tests to verify PASS**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-core -p summrise-device work_session`
Expected: PASS, including the existing `txn` tests after the signature update.

- [ ] **Step 5: Commit**

```bash
git add device/core/src/txn.rs device/device/src/txns.rs
git commit -m "feat(txn): mint stable work session ids for device-scope work"
```

### Task 2: Contract V1 — work-session attribution, fixture and TS parity

**Files:**
- Modify: `device/device/src/activity_contract.rs` (`TxnFactV1`, `SessionAttributionTxn`, `session_for_row`, `select_session`, `record_names_session`, `workspace_sessions`)
- Modify: `device/activity-contract/v1/workspace.schema.json`, `device/activity-contract/README.md`
- Create: `device/activity-contract/v1/fixtures/workspace-work-sessions.json`; Modify: `device/activity-contract/v1/fixtures/manifest.json` (keep sorted set equality)
- Modify: `device/console/web/src/activityContract.ts`
- Test: inline `activity_contract.rs` tests + the new fixture

**Interfaces:**
- Consumes: Task 1's id spellings (`work-...`); no device types cross into this pure module.
- Produces: `TxnFactV1.work_session: Option<String>` (`#[serde(default)]`); `SessionAttributionTxn::work_session(&self) -> Option<&str>`; `session_for_row` resolves `line.txn` → `txn.work_session()` when the txn has no `session`, then falls back to the existing `terminal.` argument rule; `txn.*` declaration rows still resolve to `None`.
- Produces: `select_session` accepts a work id via `record_names_session` and, in the txn-only fallback, considers `txn.session.or(txn.work_session)`; `workspace_sessions` synthesizes one `WorkspaceSessionV1` per work id with `kind: "work"`, `shell: ""`, `holder: txn.author`, `goal`/`goal_by` from the newest working txn's purpose/author, `state: "working"` while one is open, else `"closed"`, `started_at_ms` = min over its txns, sorted by the existing newest-first rule.

- [ ] **Step 1: Write the failing fixture and Rust test**

Fixture `workspace-work-sessions.json`: two device-scope txns `work-bee001-1` / `work-bee001-2` with browser-only and files-only begin rows, one terminal-bound txn, and three unattributed rows; `query.requested_session` selects the first work id. Expected view: only that work session's events (with `session: "work-bee001-1"`), the other work id present in `sessions`, no terminal session's events, unattributed rows absent; a second case with an unknown id expects `missing_session: true` and zero events. Add a Rust test asserting `session_for_row` returns `None` for a browser/files row whose txn has neither id, and that the existing fixtures' expected views are byte-identical.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device work_session && node scripts/check-activity-contract.mjs`
Expected: FAIL (field absent / fixture not in manifest / schema rejects `work_session`).

- [ ] **Step 3: Implement pure contract changes and additive schema/TS parity**

Keep the module I/O-free: no clock, env, path or new dependency (the checker enforces this). Add `work_session` to `txnFacts.properties` but not to `required`; document the additive rule and the `work-` namespace in the README; add `work_session: string | null` to the TS interface.

- [ ] **Step 4: Run tests to verify PASS**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device work_session && node scripts/check-activity-contract.mjs && node --test scripts/check-activity-contract.test.mjs && (cd device/console/web && npm run typecheck && npm test)`
Expected: PASS; all pre-existing fixtures unchanged.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/activity_contract.rs device/activity-contract/v1 device/console/web/src/activityContract.ts
git commit -m "feat(activity): attribute browser and files work to stable work sessions"
```

### Task 3: Device wiring — work ids in txn facts, selector and End work session

**Files:**
- Modify: `device/device/src/panel.rs` (`TxnFact.work_session`)
- Modify: `device/device/src/http.rs` (`txn_facts`, `panel_session_known`, `panel_session_end`)
- Modify: `device/device/src/panel_workspace.rs` (`workspace_facts`, `terminal_session`, selector markup)

**Interfaces:**
- Consumes: Task 1 `Txn::work_session()`, `TxnRegistry::working_on_work`; Task 2 `TxnFactV1.work_session`.
- Produces: `GET /api/panel/workspace?session=<work id>` returns only that work session's events; `POST /api/panel/session/<work id>/end` commits its working record; the selector lists work sessions with `data-kind="work"` and label `Work session <id>`.

- [ ] **Step 1: Write failing tests**

In `http.rs`: a fixture with a working device-scope txn and a browser begin row carrying its `txn` must yield a `TxnFact.work_session` and a workspace view selected by that id; audit-only (`retained: false`) txns have `work_session: None`. Assert `/api/panel/session/work-.../end` returns 200 and ends the record, while `/api/terminal/:id/*` and `/api/panel/browser` refuse a work id. In `panel_workspace.rs`: assert `terminal_session(&view, Some("work-..."))` is `None` (no terminal pane attaches to a work id) and that the rendered selector contains `data-kind="work"` for that id.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device work_session`
Expected: FAIL (field/path absent).

- [ ] **Step 3: Wire facts and dispatch**

Map `txn.work_session().map(WorkSessionId::as_str)` in `txn_facts` for live records only; pass it through `panel_workspace::workspace_facts`. Extend `panel_session_known` with the work-id case; in `panel_session_end`, resolve a `work-` id through `working_on_work` and otherwise keep the existing `SessionRef`/`working_on` path. In the selector, render work sessions with the fixed label and `data-kind`; in `terminal_session`, keep only ids that `SessionId::parse` accepts.

- [ ] **Step 4: Run tests to verify PASS**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device workspace_ && PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_session`
Expected: PASS, including all pre-existing session fixture tests.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/panel.rs device/device/src/http.rs device/device/src/panel_workspace.rs
git commit -m "feat(panel): expose work sessions in the workspace selector"
```

### Task 4: Operation summaries — natural language and honest status

**Files:**
- Modify: `device/device/src/activity_contract.rs` (`event_summary`, `tool_verb`), `scripts/check-activity-contract.mjs` (`toolVerbs`), plus inline tests
- Modify: `device/activity-contract/v1/fixtures/manifest.json`; Create: `device/activity-contract/v1/fixtures/workspace-operations.json`

**Interfaces:**
- Consumes: Task 2 fixtures and `WorkspaceEvent.status` strings.
- Produces: exact `event_summary` strings — `runs.exec` "Ran a command", `runs.list` "Listed runs", `runs.get` "Read a run", `forward.add` "Added a forward rule", `forward.remove` "Removed a forward rule", `forward.list` "Listed forward rules", `monitor.add` "Started watching an endpoint", `monitor.remove` "Stopped watching an endpoint", `monitor.list` "Listed watches", `monitor.probe` "Probed an endpoint", `monitor.status` "Read a watch's status", `screen.capture` "Captured the screen", `state.get` "Read device state".
- Produces: exact `tool_verb` / Node `toolVerbs` values — `runs.exec` "run a command", `runs.list` "list runs", `runs.get` "read a run", `forward.add` "add a forward rule", `forward.remove` "remove a forward rule", `forward.list` "list forward rules", `monitor.add` "watch an endpoint" (unchanged), `monitor.remove` "stop watching an endpoint", `monitor.list` "list watches" (unchanged), `monitor.probe` "probe an endpoint" (unchanged), `monitor.status` "read a watch's status", `screen.capture` "look at the screen" (unchanged), `state.get` "read device state" (unchanged). Both maps must be byte-identical for these keys; the checker enforces parity.

- [ ] **Step 1: Write failing tests and fixture**

Fixture rows: `runs.exec` ok, `forward.add` refused, `monitor.probe` failed, `screen.capture` refused, `state.get` ok, one unknown tool. Assert exact summaries and `status` values `ok`/`refused`/`failed`/`refused`/`ok`/`unknown`, and that no refusal or failure is rendered with success wording.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device operation_summary && node scripts/check-activity-contract.mjs`
Expected: FAIL (unknown tools render their raw name; checker verb map incomplete).

- [ ] **Step 3: Implement the mapping in both languages**

Add the closed `match` arms in `event_summary` and `tool_verb`, and the identical entries in `toolVerbs`; leave the unknown-tool fallback as "show the tool name, do not invent meaning".

- [ ] **Step 4: Run tests to verify PASS**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device operation_summary && node scripts/check-activity-contract.mjs && node --test --test-concurrency=1 scripts/check-activity-contract.test.mjs`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/activity_contract.rs scripts/check-activity-contract.mjs device/activity-contract/v1
git commit -m "feat(activity): summarize runs forward monitor screen and state calls"
```

### Task 5: Operations live view — loopback endpoint and fourth tab

**Files:**
- Create: `device/device/src/panel_ops.rs`
- Modify: `device/device/src/main.rs` (`mod panel_ops;`), `device/device/src/http.rs` (route + handler), `device/device/src/panel_workspace.rs` (tab/pane/CSS)
- Modify: `device/device/assets/panel-workspace.js`, `scripts/panel-workspace.test.mjs`, `scripts/device-ui-browser.mjs`, `scripts/device-ui-browser.test.mjs`, `scripts/device-ui-semantic.mjs`

**Interfaces:**
- Consumes: Task 2 `WorkspaceView` (already session-filtered) and Task 4 summaries; Task 3 panel token gate helpers.
- Produces: `GET /api/panel/ops?session=<id|machine>&limit=<n>` → `OperationsView { schema_version: 1, session, machine_work, operations, truncated }` with at most 50 `OperationSummary { id, at_ms, time, tool, group, summary, status, session, txn, outcome, key }`; `panel_ops::project(facts, requested, limit, source_boot)` filters `panel_workspace::project(...).events` by the Task 4 tool prefixes, so it inherits session isolation unchanged.
- Produces: DOM ids `#ops-tab` (`data-view="operations"`, label "Operations"), `#ops-pane`, `#ops-list`, `#ops-status`; `#live-tabs` remains a 2-column grid (Terminal/Browser row 1, Files/Operations row 2 — remove the old `#files-tab` full-row rule).

- [ ] **Step 1: Write failing tests**

Rust: `/api/panel/ops` refuses a non-loopback peer and a missing/wrong panel token; a selected session returns only that session's operation rows, `machine` returns only unattributed rows, an unknown id returns `missing_session` with zero rows, `limit` clamps to `1..=50`. Node: extend the `panel-workspace.test.mjs` helper slice (pure render helpers must stay between `function statusLabel(` and `async function pollWorkspace(`) with a render test; extend `device-ui-browser.test.mjs` with tab switching, "only this tab polls", and stop-on-leave assertions; extend semantic fixtures with the new tab role/name.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_ops && node --test --test-concurrency=1 scripts/panel-workspace.test.mjs scripts/device-ui-browser.test.mjs`
Expected: FAIL (route/DOM absent).

- [ ] **Step 3: Implement endpoint and view**

`panel_ops::project` must not re-derive attribution; it filters the already-projected events. The JS keeps an ops generation counter, polls only while the tab is visible, and never reuses a stale response after a session change. Unknown/empty states say so explicitly; no suppressed statuses.

- [ ] **Step 4: Run tests to verify PASS**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_ops && node --test --test-concurrency=1 scripts/panel-workspace.test.mjs scripts/device-ui-browser.test.mjs`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/panel_ops.rs device/device/src/main.rs device/device/src/http.rs device/device/src/panel_workspace.rs device/device/assets/panel-workspace.js scripts/panel-workspace.test.mjs scripts/device-ui-browser.mjs scripts/device-ui-browser.test.mjs scripts/device-ui-semantic.mjs
git commit -m "feat(panel): add bounded operations live view"
```

### Task 6: Bounded Files preview — capability and endpoint

**Files:**
- Modify: `device/device/src/capabilities/files.rs` (`read_preview`, shared file resolver, tests), `device/device/src/http.rs` (route + handler + tests)

**Interfaces:**
- Consumes: `files::validate`, `canonical_root`, `canonicalize`, `ensure_inside`, `FilesError` already in `capabilities/files.rs`; `panel_files_query`/`panel_files_refusal` and `FilesListing` patterns in `http.rs`.
- Produces: `files::read_preview(root: &Path, rel: &Path, max_bytes: usize) -> Result<Preview, FilesError>` with `Preview { bytes: usize, truncated: bool, text: String }`, plus a typed `FilesError::NotText` (safe display text, no byte dump); `pub(crate) const PREVIEW_MAX_BYTES: usize = 64 * 1024` in `http.rs`.
- Produces: `GET /api/panel/files/preview?path=<rel>` → `{ root: "workspace", path, encoding: "utf8", bytes, truncated, text }`; errors use the panel error shape (`bad_query`, `bad_path`, `not_text`, `too_large`, `not_found`, `outside_workspace`, `unauthorized`, `loopback_only`) with no host path.

- [ ] **Step 1: Write failing tests**

Capability tests: normal UTF-8 file; a file larger than the cap returns the first-cap bytes with `truncated: true`; invalid UTF-8 refuses with `not_text`; absolute path, `..`, non-UTF-8 name, symlink escaping the root and a directory path are refused using the existing vocabulary; errors carry no absolute path. Endpoint tests: loopback + token gates, only `path` accepted (a `root` parameter is refused), normalized path echoed, no host path or write field in the answer.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device preview`
Expected: FAIL (`read_preview`/route absent).

- [ ] **Step 3: Implement the reader and route**

Factor the containment checks from `files::read` into a shared resolver so preview and MCP read cannot drift; `read_preview` reads at most `max_bytes` bytes from metadata-then-handle, refuses non-UTF-8, and reports truncation from the checked length. Leave `files::read` behavior unchanged. Reuse `panel_files_query` with a `path`-only rule, cap with `PREVIEW_MAX_BYTES`, map `FilesError` through the existing refusal helper.

- [ ] **Step 4: Run tests to verify PASS**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device preview && PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_files_api`
Expected: PASS; pre-existing Files listing tests unchanged.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/capabilities/files.rs device/device/src/http.rs
git commit -m "feat(panel): add bounded read-only file preview endpoint"
```

### Task 7: Files preview UI — per-file action, focus and 390px layout

**Files:**
- Modify: `device/device/src/panel_workspace.rs` (per-file button, preview region, CSS), `device/device/assets/panel-workspace.js`, `scripts/panel-workspace.test.mjs`, `scripts/device-ui-browser.mjs`, `scripts/device-ui-browser.test.mjs`, `scripts/device-ui-semantic.mjs`, `scripts/panel-preview.sh` (fixture copy check)

**Interfaces:**
- Consumes: Task 6 endpoint and `FilesEntry.kind`; Task 3 panel token meta tag; Task 5 ops tab grid.
- Produces: buttons `id="files-preview"` with `data-path`, pane `<pre id="files-preview-text">`, status `id="files-preview-status"`, close button `id="files-preview-close"`; preview state is local to the Files pane and invalidated on path change, tab change and `pagehide`.

- [ ] **Step 1: Write failing tests**

Node harness: a file row renders a Preview button only for `kind === "file"`, preview fetch uses the token header and encoded `path`, a stale generation response is ignored, `not_text`/`too_large` refusals keep the last good preview and show their own message, and focus returns to the button on close. Browser fixture: 390px and 1280px cases assert no horizontal overflow and keyboard reachability; semantic fixture asserts the new controls' roles/names without exposing file content.

- [ ] **Step 2: Run tests to verify RED**

Run: `node --test --test-concurrency=1 scripts/panel-workspace.test.mjs scripts/device-ui-browser.test.mjs`
Expected: FAIL (DOM/helpers absent).

- [ ] **Step 3: Implement SSR and JS**

Keep new pure helpers inside the harness's extractable slice; the preview pane is `hidden` until a successful answer, first paint says "Loading workspace preview…", truncation is stated as "first 64 KiB only" and never presented as the whole file. Tab switching increments the same `filesGeneration` guard already used by the listing.

- [ ] **Step 4: Run tests to verify PASS**

Run: `node --test --test-concurrency=1 scripts/panel-workspace.test.mjs scripts/device-ui-browser.test.mjs && SUMMRISE_DEVICE_UI_OUT=/tmp/panel-stage-3-chrome PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance`
Expected: PASS; `driver.exit` contains `0`; cast evidence still has distinct frames; no overflow at 390/1280/1440.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/panel_workspace.rs device/device/assets/panel-workspace.js scripts/panel-workspace.test.mjs scripts/device-ui-browser.mjs scripts/device-ui-browser.test.mjs scripts/device-ui-semantic.mjs scripts/panel-preview.sh
git commit -m "feat(panel): preview bounded file content in the live view"
```

### Task 8: Whole-branch gate and review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-01-panel-stage-3.md`

**Interfaces:**
- Consumes: all prior tasks; no production changes expected here (fixes go back to their owning task).

- [ ] **Step 1: Run the portable gate**

Run: `PATH=/home/zss/.cargo/bin:$PATH scripts/check.sh`
Expected: every CI-derived cargo and shell step exits 0 (format, clippy, workspace tests, architecture, smokes).

- [ ] **Step 2: Run contract, JS and console gates**

Run: `node scripts/check-activity-contract.mjs && node --test --test-concurrency=1 scripts/*.test.mjs && (cd device/console/web && npm run typecheck && npm test)`
Expected: PASS; the Node gate is sequential because concurrent Chromium launches cause environment timeouts.

- [ ] **Step 3: Run the real-Chrome and layout gates**

Run: `SUMMRISE_DEVICE_UI_OUT=/tmp/panel-stage-3-final PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance` and `SUMMRISE_PANEL_DIR=/tmp/panel-stage-3-pages PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored render_panel_for_review && CHROME=/usr/bin/google-chrome-stable node scripts/layout-gate.mjs /tmp/panel-stage-3-pages 390 1280 1440`
Expected: driver exit `0`; layout gate exit `0` at all widths; insufficient cast frames or overflow is a failure, not a threshold change.

- [ ] **Step 4: Write the review note and commit**

Record the evidence paths, the exact commands above, the `work-` id samples, a "Machine work" example that stayed unattributed, one refused preview, and the deferred items (no file diff, no implicit panel work session, no hosted multi-user panel). Check every Spec §验收标准 line and §6 deferred line against an evidence path.

```bash
git add docs/superpowers/reviews/2026-12-01-panel-stage-3.md
git commit -m "docs(panel): record Stage 3 verification"
```

---

## Task Ordering and Dependencies

| Task | Depends on | Reason |
| --- | --- | --- |
| 1 | — | Foundational id type and mint path; no device/panel code can name it before this. |
| 2 | 1 | Contract semantics consume the id spelling; schema/TS must move with the Rust field. |
| 3 | 1, 2 | Panel facts and selectors consume both the minted field and the contract rules. |
| 4 | 2 | Summary mapping and fixtures live in the same pure contract module. |
| 5 | 2, 3, 4 | Operations view filters the already-correct projection and needs the token gate. |
| 6 | 3 | New endpoint follows the established panel loopback/token/Files patterns. |
| 7 | 5, 6 | UI needs both new endpoints and the final tab grid. |
| 8 | 1–7 | Whole-branch gate and review note. |

Sequential dispatch is required for all tasks that edit `device/device/src/http.rs`, `panel_workspace.rs` or `activity_contract.rs` (Tasks 2/3/4/5/6/7); they write overlapping files. Each task ends with its own RED→GREEN evidence and its own commit, so a reviewer can reject one without disturbing its neighbours.
