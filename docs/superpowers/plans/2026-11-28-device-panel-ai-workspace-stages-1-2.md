# Device Panel AI Workspace Stages 1–2 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rebuild the device-local `/panel` around a left AI event stream and a right live Terminal/Browser view, with Session selection and honest operation results.

**Architecture:** Keep the panel server-rendered in Rust + maud. Add one focused `panel_workspace` module for projection/rendering, one loopback JSON endpoint polled once per second for events, and loopback panel-token endpoints around the existing `BrowserRegistry`. Terminal keeps its existing long-poll stream; Browser uses `browser.cast` at 200 ms with screenshot fallback.

**Tech Stack:** Rust, axum, maud, serde_json, existing `PtyRegistry` / `BrowserRegistry` / transaction registry, vanilla browser JavaScript, existing Chrome CDP acceptance driver.

**Spec:** [本地面板：AI 操作优先与 Session 工作区](../specs/2026-11-28-device-panel-focus-design.md)

## Global Constraints

- `/panel` and every new `/api/panel/*` route remain loopback-only; JSON/action routes require `x-summrise-panel`.
- Do not print the panel token or install token in HTML, JSON, logs, screenshots, or test evidence.
- Reuse `summrise_ui` tokens; no new theme, framework, CDN, or npm runtime dependency.
- Event window is bounded to 50 calls; the audit tail remains bounded to 200 lines.
- Workspace polling interval is 1,000 ms; Browser cast polling is 200 ms; screenshot fallback is 1,500 ms.
- Unknown Session ids, missing receipts, failed calls, refusals, and stale live data remain explicit; never infer success.
- Terminal, Browser, and Files are resources under a work Session; machine-scope operations stay in Machine work.
- No deployment, device upgrade, push, or merge to `main` without separate user authorization.
- Current workspace has unrelated edits; execute in an isolated worktree and do not include them.
- Tests must not launch a developer browser or user-session browser; inject a headless-only fixture registry pinned to a fake executable.

## Review Focus

- **Browser-only or Files-only calls with a retained transaction Session:** group them under that Session even when no Terminal argument exists; test a `browser.open` row whose `txn` resolves to `session-2`.
- **A call whose `txn.begin` rotated out of the 200-line tail:** keep the live registry Session when retained, otherwise show Machine work/unknown rather than guessing; test a working transaction with no declaration row.
- **A running call that later fails:** the one-second poll must update the existing row instead of appending a duplicate or leaving it Working; test begin-only followed by end with `ok:false`.
- **Browser cast failure or tab switch:** stop polling the old target, fall back to one screenshot, and never display another tab's frame; test target A → B and a cast error.
- **Narrow screen and long command/URL/path:** no horizontal overflow or clipped controls at 390 px; test `panel-workspace-bounded-long` with 200-character arguments.

---

## File Structure

- Create `device/device/src/panel_workspace.rs`: workspace DTOs, Session selection/projection, natural-language event summaries, SSR markup, CSS, and vanilla JS for polling/tab-follow.
- Modify `device/device/src/main.rs`: register `mod panel_workspace`.
- Modify `device/device/src/panel.rs`: accept a requested Session, replace the old main-page card/timeline composition with the workspace, retain enrollment/update/diagnostics forms inside collapsed Machine details.
- Modify `device/device/src/activity.rs`: expose the existing Session selection rule for reuse without changing Activity behavior.
- Modify `device/device/src/http.rs`: workspace JSON route, Browser loopback API, Browser registry in `AppState`, fixture cases, and security tests.
- Create `device/device/assets/panel-workspace.js`: event polling, Session/tab behavior, Browser controls and cast/screenshot rendering.
- Modify `device/device/assets/panel-terminal.js`: attach the selected Session's terminal and fit only when the Terminal view is visible.
- Modify `scripts/device-ui-browser.mjs` and `scripts/device-ui-browser.test.mjs`: workspace fixtures, live update assertions, Browser cast assertions, and 390 px geometry.
- Modify `scripts/panel-preview.sh`: copy the new workspace script and render the new fixture pages.

---

### Task 1: Workspace projection and Session selection

**Files:**
- Create: `device/device/src/panel_workspace.rs`
- Modify: `device/device/src/main.rs:20-34`
- Modify: `device/device/src/activity.rs:1380-1430`
- Modify: `device/device/src/mcp.rs:2240-2300`
- Test: `device/device/src/panel_workspace.rs` unit tests and `device/device/src/mcp.rs` audit-summary tests

**Interfaces:**
- Consumes: `panel::PanelFacts`, `panel::SessionFacts`, `panel::TxnFact`, `panel::call_pairs`.
- Produces:
  - `pub(crate) const WORKSPACE_EVENTS: usize = 50`
  - `pub(crate) struct WorkspaceSession`
  - `pub(crate) struct WorkspaceEvent`
  - `pub(crate) struct WorkspaceCounts`
  - `pub(crate) struct WorkspaceView`
  - `pub(crate) fn project(facts: &PanelFacts, requested: Option<&str>, limit: usize) -> WorkspaceView`
  - `pub(crate) fn session_for_row(line: &serde_json::Value, txns: &[TxnFact]) -> Option<String>`
  - `activity::select_session(sessions: &[SessionFacts], txns: &[TxnFact], requested: Option<&str>) -> Option<String>`

- [ ] **Step 1: Write failing Session-selection tests**

Add tests asserting the existing precedence is preserved: explicit known Session; unknown id selects nothing; working live Session; newest live Session; newest transaction-only Session. Add a workspace test asserting `requested = Some("machine")` produces `machine_work = true` and `selected_session = None`.

- [ ] **Step 2: Run the tests and verify they fail**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device workspace_selection`
Expected: FAIL because `select_session` and `panel_workspace` do not exist.

- [ ] **Step 3: Extract `activity::select_session` without changing Activity behavior**

Move the body of `selected_session` into `pub(crate) fn select_session(...)`. Keep `selected_session(facts)` as a wrapper passing `facts.sessions`, `facts.txns`, and `facts.selected_session`.

- [ ] **Step 4: Implement workspace DTOs and `session_for_row`**

`WorkspaceEvent` fields are exactly: `id`, `at_ms`, `time`, `tool`, `group`, `summary`, `status`, `session`, `txn`, `args`, `outcome`. `WorkspaceView` fields are exactly: `selected_session`, `machine_work`, `missing_session`, `sessions`, `events`, `counts`, `truncated`, `audit_unreadable`.

`session_for_row` uses the row's `txn` against `TxnFact.session`; only `terminal.*` may fall back to `session=<id>` in `args`. `txn.*` declaration rows return no Session. Add a credential-free `url=` audit summary for `browser.open` and `browser.navigate`: parse the URL, keep only scheme/host/optional port/path, drop userinfo/query/fragment, reject invalid or hostless input, and cap at 200 characters.

- [ ] **Step 5: Write failing projection tests**

Assert:
- `browser.open` with `txn=txn-b` appears under `session-b` even without terminal args.
- a terminal call with `session=session-a` and no transaction appears under `session-a`.
- a `files.write` with no Session appears only in Machine work.
- a working transaction whose `txn.begin` row is outside the tail still groups its call under the retained Session.
- Session state is `working` with an open transaction, `created` for a live Session with no recorded call, `idle` for a live Session with a call but no open transaction, and `closed` for a transaction-only Session.
- `terminal.read`, `terminal.resize`, `browser.cast`, and `browser.screenshot` polling reads are excluded from the workspace feed; `terminal.create/write/close` and `browser.open/navigate/close/shutdown` remain visible.
- newest-first ordering, 50-event cap, and whole-window counts.
- a begin-only row is `running`; a later end with `ok:false` becomes `failed` with the same `id`; a deny decision is `refused`.
- `browser.open` summary is `Opened <url>` using the real `mcp::summarize_args` producer; `browser.eval` summary is `Operated a browser page`; `terminal.write` summary is `Typed into a terminal`; unknown tools keep their tool name.
- `audit=None` sets `audit_unreadable=true`; `Some(empty)` leaves it false.

- [ ] **Step 6: Run the tests and verify they fail**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device workspace_projection`
Expected: FAIL because `project` is not implemented.

- [ ] **Step 7: Implement `project` and refactor HTTP Session facts to use it**

Build known Sessions from live `SessionFacts` plus transaction-only ids. Resolve selection with `activity::select_session`; treat `"machine"` as Machine work. Pair audit rows with `panel::call_pairs`, attach Session with `session_for_row`, project newest-first, then apply the requested limit. Counts cover the whole filtered window, not only the returned page.

In `http::session_facts`, compute `txn_facts` once and use `panel_workspace::session_for_row` instead of the current registry-only `row_session` helper.

- [ ] **Step 8: Run workspace and Activity tests**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device workspace_`
Expected: PASS. Also run `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device activity::tests::the_selection_rule_prefers_the_working_session_then_the_newest_then_the_record` and expect PASS.

- [ ] **Step 9: Commit**

```bash
git add device/device/src/main.rs device/device/src/activity.rs device/device/src/mcp.rs device/device/src/panel_workspace.rs device/device/src/http.rs
git commit -m "feat(device): project AI workspace events by session"
```

---

### Task 2: Loopback workspace JSON endpoint

**Files:**
- Modify: `device/device/src/http.rs:164-255`
- Modify: `device/device/src/http.rs:605-720`
- Test: `device/device/src/http.rs` tests

**Interfaces:**
- Consumes: `panel_workspace::project`, `PanelFacts`, `ActivityFacts`.
- Produces: `GET /api/panel/workspace?session=<id|machine>&limit=<1..=50>` returning `WorkspaceView`.

- [ ] **Step 1: Write failing endpoint tests**

Add tests asserting:
- missing panel token → `403`;
- non-loopback peer → `403`;
- default response has at most 50 events and includes `sessions`, `counts`, `truncated`;
- `limit=999` clamps to 50 and `limit=0` clamps to 1;
- `session=unknown` returns 200 with `missing_session=true` and no events;
- `session=machine` returns only events with no Session.

- [ ] **Step 2: Run the tests and verify they fail**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_workspace_api`
Expected: FAIL with 404 because the route is absent.

- [ ] **Step 3: Add the route and query type**

Add `WorkspaceQuery { session: Option<String>, limit: Option<u64> }` and `panel_workspace_api(...) -> Response`. Check loopback and `app.panel_authorized`, then call `panel_facts(&app)` and `panel_workspace::project`.

- [ ] **Step 4: Run endpoint tests**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_workspace_api`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/http.rs
git commit -m "feat(device): serve the loopback AI workspace feed"
```

---

### Task 3: Server-rendered AI workspace and simplified Terminal

**Files:**
- Create: `device/device/src/panel_workspace.rs` render/CSS section
- Modify: `device/device/src/panel.rs:456-998`
- Modify: `device/device/src/http.rs:551-603`
- Modify: `device/device/assets/panel-terminal.js:266-300`
- Modify: `scripts/device-terminal.test.mjs`
- Test: `device/device/src/panel.rs` and `device/device/src/panel_workspace.rs` render tests

**Interfaces:**
- Consumes: `WorkspaceView`, existing enrollment/update/diagnostics markup, existing terminal element ids.
- Produces: `panel::page(facts: &PanelFacts, requested_session: Option<&str>) -> Markup` and `panel::enroll_result(facts, outcome, requested_session)`.

- [ ] **Step 1: Write failing render tests**

Assert the panel contains:
- one `<h1>` and the existing `id="content"` landmark;
- `id="workspace-events"`, `id="live-tabs"`, `id="terminal-pane"`, `id="browser-pane"`, `id="files-pane"`;
- `id="session-select"` and `data-session` links;
- `id="follow-current"` with `aria-pressed="true"`;
- no `.timeline` card and no raw Timeline rows on `/panel`;
- enrollment, update, diagnostics, and MCP config forms/actions still present inside `id="machine-details"`;
- serial fields are inside a closed `details` element named `Advanced serial settings`;
- Terminal pane carries `data-session="<selected-id>"` when a Terminal Session is selected.

- [ ] **Step 2: Run render tests and verify they fail**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device workspace_render`
Expected: FAIL because the old card composition is still rendered.

- [ ] **Step 3: Implement the workspace shell**

Render the hero, left activity panel, right Live view tabs, and collapsed Machine details. Terminal is the only enabled view in this task; Browser and Files tabs are disabled with honest “available in the next stage” text. Connection/enrollment/MCP config live inside Machine details.

- [ ] **Step 4: Simplify Terminal controls and selected-session attach**

Keep `term-pty`, `term-serial`, `term-close`, `term-host`, and `term-status` ids. Move serial port/baud fields into `details`. Any explicitly selected Session id must reach `#terminal-pane` as `data-session`, including SSH and stale/closed ids. In `panel-terminal.js`, never substitute the first session for an explicit selection; report it unavailable when absent. Fallback to the first session is allowed only when no Session was explicitly selected. Add a `summrise:terminal-view` listener that calls `fit.fit()` and focuses only when the pane is visible. Open `machine-details` when an enrollment outcome exists so the result is visible.

- [ ] **Step 5: Run render and terminal tests**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device workspace_render`
Expected: PASS. Run `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_terminal` and expect PASS.

- [ ] **Step 6: Update preview rendering**

Update `render_panel_for_review` to write `panel.html`, `panel-empty.html`, `panel-fresh.html`, `panel-workspace-working.html`, `panel-workspace-machine.html`, and `panel-workspace-bounded-long.html`. Update `scripts/panel-preview.sh` to copy `panel-workspace.js`. Keep the existing fixture count at 15 for this task, but change the `panel-unreadable` marker to `id="workspace-unreadable"`; preserve the `panel-bounded-long` sentence “The newest 200 lines; older lines are not shown.” in the workspace note.

- [ ] **Step 7: Commit**

```bash
git add device/device/src/panel.rs device/device/src/panel_workspace.rs device/device/src/http.rs device/device/assets/panel-terminal.js scripts/device-terminal.test.mjs scripts/panel-preview.sh
git commit -m "feat(device): render the AI workspace and simplify terminal entry"
```

---

### Task 4: Browser loopback API around the existing registry

**Files:**
- Modify: `device/device/src/http.rs:83-148`
- Modify: `device/device/src/http.rs:164-255`
- Modify: `device/device/src/capabilities/browser.rs:1720-1790`
- Test: `device/device/src/http.rs` tests and `device/device/src/capabilities/browser.rs` constructor tests

**Interfaces:**
- Consumes: `browser::BrowserRegistry::{list,open,navigate,close,shutdown,cast,cast_stop,screenshot}`.
- Produces:
  - `GET /api/panel/browser`
  - `POST /api/panel/browser/open` `{url}`
  - `POST /api/panel/browser/navigate` `{target,url}`
  - `POST /api/panel/browser/close` `{target}`
  - `POST /api/panel/browser/stop`
  - `GET /api/panel/browser/cast?target=<id>`
  - `GET /api/panel/browser/screenshot?target=<id>`
  - `POST /api/panel/browser/cast/stop` `{target}`

- [ ] **Step 1: Write failing security and shape tests**

Assert every route refuses a missing panel token and a non-loopback peer before calling Chrome. Assert `open` rejects an empty URL with `400 invalid_url`; `navigate`/`close`/`cast` reject an empty target with `400 invalid_target`; `UnknownTarget` maps to `404 unknown_target`; Chrome launch/timeout/protocol errors map to `502 browser_unavailable` with the device sentence.

- [ ] **Step 2: Run tests and verify they fail**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_browser_api`
Expected: FAIL with 404.

- [ ] **Step 3: Add the Browser registry to `AppState`**

Clone the existing `Arc<BrowserRegistry>` into `AppState` while still returning it from `router_with` for process shutdown. Add `panel_browser_allowed(app, peer, headers)` using the same loopback + panel-token rule as Terminal. Add a test-only explicit-Chrome constructor with `allow_user_session=false` and a panel-router override so API tests cannot honor inherited `SUMMRISE_CHROME` or `SUMMRISE_BROWSER_VISIBLE`; production construction remains unchanged.

- [ ] **Step 4: Implement the routes and error mapping**

Cast returns `{target, data, bytes, at_ms, stream:true}`; screenshot returns `{target, data, bytes, at_ms, stream:false}`. List filters Chrome-internal targets using the same scheme rules as Console `BrowserPane`. Audit only `open`, `navigate`, `close`, and `stop` with `panel_call_begin` / `panel_call_end`; do not audit every list/cast/screenshot poll. Do not expose `browser.eval` or arbitrary CDP in this stage.

- [ ] **Step 5: Run API tests**

Run: `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device panel_browser_api`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add device/device/src/http.rs device/device/src/capabilities/browser.rs
git commit -m "feat(device): expose protected local browser controls"
```

---

### Task 5: Live Browser view, event polling, and follow-current behavior

**Files:**
- Create: `device/device/assets/panel-workspace.js`
- Modify: `device/device/src/panel_workspace.rs` render/CSS section
- Modify: `device/device/src/panel.rs` script tags
- Modify: `device/device/src/http.rs:205-242`
- Modify: `device/device/assets/panel-terminal.js`
- Modify: `scripts/device-ui-browser.mjs:13-18`
- Modify: `scripts/device-ui-browser.test.mjs`
- Test: `device/device/src/http.rs` ignored `device_ui_browser_acceptance`

**Interfaces:**
- Consumes: `/api/panel/workspace`, `/api/terminal/*`, Browser routes from Task 4.
- Produces: `panel-workspace.js` served at `/panel/panel-workspace.js`; enabled Browser tab; 1 s event polling; 200 ms cast polling; 1.5 s screenshot fallback.

- [ ] **Step 1: Write failing browser-acceptance cases**

Add required fixture cases:
- `panel-workspace-working`: selected Session, Terminal event, Browser event, Follow enabled;
- `panel-workspace-machine`: Machine work selected, no Session resources;
- `panel-workspace-empty`: no Session and no events;
- `panel-workspace-browser`: real browser target and at least two distinct cast frames while the page changes;
- `panel-workspace-bounded-long`: long URL/command/path at 390 px with no overflow.

Update the fixture manifest count from 15 to 20 and its marker assertions. Add driver assertions that a begin-only event later updates to failed without duplicate DOM ids, manual tab selection disables Follow, switching Browser targets stops requesting the old target, a cast error switches to the labelled screenshot fallback, and a workspace fetch failure keeps the last rows while showing “Live updates disconnected”.

- [ ] **Step 2: Run the driver unit tests and verify they fail**

Run: `node --test scripts/device-ui-browser.test.mjs`
Expected: FAIL because the new required cases are absent.

- [ ] **Step 3: Implement workspace polling and tab behavior**

Read the panel token from the existing meta tag. Poll `/api/panel/workspace?session=<selected>&limit=50` every 1,000 ms with `x-summrise-panel`. Deduplicate by event `id`; update status/time/outcome in place. SSR rows must carry stable `data-evidence` hooks, including an always-present hidden Transaction cell, so polling never appends a duplicate Evidence disclosure. Render Working/Done/Failed/Refused/Unknown while preserving raw `data-status`. On fetch failure show “Live updates disconnected” and retain the last facts.

Default Follow is true. A latest `browser.*` event opens Browser; a latest `terminal.*` event opens Terminal. Manual tab selection sets Follow false. Session links navigate with `?session=` and do not mutate the event list client-side.

- [ ] **Step 4: Implement Browser controls and cast loop**

When Browser becomes visible, list targets with an independent 5 s bound. Address + Open new tab calls `/open`; Navigate, Close tab, and Stop browser call their routes. Serialize panel Browser actions in click order and wait for each real router response; do not client-timeout action POSTs. For the selected target, request `/cast` every 200 ms and render `data:image/jpeg;base64,...` only when `answer.target === selectedTarget`. On cast error, request `/screenshot` at most every 1,500 ms and label the view “Screenshot fallback”. On target change, pane hide, or `pagehide`, call `/cast/stop` for the old target and clear its timer. Never render a frame whose target id is not the selected id.

- [ ] **Step 5: Enable the Browser pane and wire Terminal visibility**

Remove the disabled Browser placeholder. Add target select, address bar, Open/Navigate/Close/Stop controls, frame image, status line, and last-frame time. Dispatch `summrise:terminal-view` when Terminal becomes visible so xterm fits the now-visible pane.

- [ ] **Step 6: Run driver unit tests**

Run: `node --test scripts/device-ui-browser.test.mjs`
Expected: PASS.

- [ ] **Step 7: Run the real browser acceptance gate**

Run: `SUMMRISE_DEVICE_UI_OUT=/tmp/device-panel-workspace-acceptance cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance`
Expected: PASS; `/tmp/device-panel-workspace-acceptance/driver.exit` contains `0`; cast evidence contains at least two distinct frames; 390 px cases report no overflow.

- [ ] **Step 8: Commit**

```bash
git add device/device/assets/panel-workspace.js device/device/assets/panel-terminal.js device/device/src/panel.rs device/device/src/panel_workspace.rs device/device/src/http.rs scripts/device-ui-browser.mjs scripts/device-ui-browser.test.mjs
git commit -m "feat(device): stream live browser and AI operation views"
```

---

### Task 6: Full verification and review evidence

**Files:**
- Modify only if a gate exposes a defect; keep fixes in the owning task's files.
- Create: `docs/superpowers/reviews/2026-11-28-device-panel-ai-workspace.md`

**Interfaces:**
- Consumes: all prior tasks.
- Produces: passing test/build/layout/browser evidence and a short review note.

- [ ] **Step 1: Run formatting and static checks**

```bash
cargo fmt --manifest-path device/Cargo.toml --all -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings
```
Expected: both exit 0.

- [ ] **Step 2: Run the complete device test suite**

```bash
cargo test --manifest-path device/Cargo.toml -p summrise-device
```
Expected: PASS, including the new workspace, Browser API, render, and security tests.

- [ ] **Step 3: Render preview pages and run the layout gate**

```bash
dir=$(mktemp -d)
SUMMRISE_PANEL_DIR="$dir" cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored render_panel_for_review
mkdir -p "$dir/panel"
cp device/device/assets/* "$dir/panel/"
CHROME=/usr/bin/google-chrome-stable node scripts/layout-gate.mjs "$dir" 390 1280
rm -rf "$dir"
```
Expected: layout gate exits 0 at both widths.

- [ ] **Step 4: Re-run browser acceptance and preserve evidence**

```bash
SUMMRISE_DEVICE_UI_OUT=/tmp/device-panel-workspace-final cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance
```
Expected: PASS and `driver.exit = 0`.

- [ ] **Step 5: Review the final diff against the spec**

Check Session isolation, Machine work, unknown/failed/refused states, Browser target isolation, token boundaries, 390 px layout, and preserved enrollment/update/diagnostics actions. Record evidence paths and any deferred stage-3 items in the review note.

- [ ] **Step 6: Commit the review note**

```bash
git add docs/superpowers/reviews/2026-11-28-device-panel-ai-workspace.md
git commit -m "docs(device): record AI workspace verification"
```

---

## Deferred to Separate Plans

- Files preview/diff and bounded file content rendering.
- Runs / Forward / Monitor / Screen specialized live views.
- Stable `work_session_id` for Browser/Files-only work without a Terminal Session.
- Multi-user remote access, deployment, signed release, and device upgrade.
