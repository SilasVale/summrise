# Device Panel Files Read-Only V1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Add a safe, read-only Files listing to the local device panel, with a real-browser UI and an independent security/UX review.

**Architecture:** Reuse the existing `capabilities::files` sandbox for all path validation and listing. Expose one loopback- and panel-token-protected JSON endpoint, then render its bounded directory listing in the existing panel workspace without adding file-content reads or write operations.

**Tech Stack:** Rust/Axum, existing panel JavaScript, Node tests, real-Chrome semantic/layout/interaction gates.

**Spec:** `docs/superpowers/specs/2026-11-28-device-panel-focus-design.md` (阶段 3 Files); the narrower V1 contract is the task board captured in session `session-470b9cbd-3b6d-4b7d-b7eb-ad777c34a3e6`, tasks 54–56.

## Global Constraints

- Only `app.config.files_root` is visible, under the literal root label `workspace`; never expose `files_shared_root`, absolute host paths, file bytes, or symlink targets.
- All listing behavior reuses `capabilities::files` validation and limits; unknown, refused, empty, and failed states must not render as success.
- The endpoint requires loopback plus this boot's panel token, like the other panel reads.
- V1 is listing only: no preview, diff, upload, delete, rename, or write action.
- Preserve existing panel routes, tokens, browser/terminal behavior, and compatibility paths.
- Commit, push, publish, and deploy when necessary, after confirming target, permissions, version, and rollback; a version release follows the normal merge-to-`main`, push, tag/publish, and deploy flow. Do not upgrade a user device unless the deployment explicitly requires it and is verified; non-release iterations do not merge `main` early.

## Review Focus

- Escaping symlinks and `..`/absolute paths must be refused without naming the target.
- Non-UTF-8 names and over-cap directories must fail closed without partial data.
- Missing/wrong token and non-loopback peers must receive stable refusals.
- UI breadcrumbs must never escape the workspace root or fabricate a successful path.
- Empty, loading, refused, and failed listings must be distinguishable to sighted, keyboard, and assistive-technology users.

---

### Task 56: Files Read-Only API

**Files:**
- Modify: `device/device/src/http.rs`
- Create: `docs/superpowers/reviews/2026-11-30-panel-files-listing.md`

**Interfaces:**
- Consumes: `capabilities::files::{list, Entry, Kind, FilesError, MAX_LIST_ENTRIES}` and `AppState.files_root`.
- Produces: `GET /api/panel/files?path=<relative path>` returning `{root:"workspace",path,entries:[{name,kind,len}],truncated:false}` or the panel's stable `{error,detail}` refusal shape.

- [x] Run the existing `panel_files_api` tests and record the baseline.
- [x] Add any missing failing behavior test before changing production code; run it and confirm the expected failure.
- [x] Complete or correct the endpoint so auth, query parsing, sandboxing, sorting, bounds, normalization, and refusal mapping satisfy the interface.
- [x] Write the design/security ruling document, including why over-cap is refused rather than truncated and why `truncated` remains `false` in V1.
- [x] From `device/`, run `PATH=/home/zss/.cargo/bin:$PATH cargo fmt --check`, `PATH=/home/zss/.cargo/bin:$PATH cargo clippy -p summrise-device --all-targets -- -D warnings`, and `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-device`.
- [x] Commit the API and ruling document.

### Task 54: Files Read-Only Panel UI

**Files:**
- Modify: `device/device/src/panel_workspace.rs`
- Modify: `device/device/assets/panel-workspace.js`
- Modify: `scripts/device-ui-browser.mjs`
- Modify: `scripts/device-ui-semantic.mjs`
- Modify only if routing requires it: `device/device/src/http.rs`

**Interfaces:**
- Consumes: Task 56's endpoint and refusal shape.
- Produces: an enabled Files tab with breadcrumb navigation, directory/file/other rows, empty/loading/retry/refused states, and no content preview or host path.

- [x] Add failing Node behavior tests for opening Files, loading root/subdirectory, breadcrumb return, empty state, refusal, and retry.
- [x] Add a real-Chrome fixture with seeded workspace entries and failing/empty directories; run it to confirm the new expectations fail before implementation.
- [x] Implement the Files tab and fetch/render lifecycle using the existing panel state and styling patterns.
- [x] Add semantic, layout, and keyboard assertions for every Files fixture and interaction; keep unknown/refused states explicit.
- [x] Run `node --test --test-concurrency=1 scripts/*.test.mjs`, the full Rust suite, and `SUMMRISE_DEVICE_UI_OUT=/tmp/device-panel-files-v1 PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance`; require all cases/interactions green with no threshold weakening. The Node gate is sequential because multiple test files otherwise launch competing Chromium instances and produce environment timeouts.
- [x] Commit the UI and tests.

### Task 55: Independent Files Layer Review

**Files:**
- Create: `docs/superpowers/reviews/2026-11-30-panel-files-readonly-review.md`

**Interfaces:**
- Consumes: the committed Task 56 + Task 54 diff, implementer reports, and real-Chrome evidence.
- Produces: a read-only verdict covering security, spec compliance, code quality, UI honesty, and gate integrity.

- [x] Review the complete Files diff and evidence; verify sandbox reuse, response bounds, refusal privacy, root isolation, and absence of content/write surfaces.
- [x] Verify the UI's empty/loading/refused/failure states, breadcrumb bounds, and real-Chrome interactions without rerunning unchanged suites unnecessarily.
- [x] Record Approved or actionable findings by severity in the review document.
- [x] If findings require fixes, return them to the owning task and repeat its scoped review before completion.
