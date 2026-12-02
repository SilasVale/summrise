# Device Panel Semantic Acceptance V1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a privacy-bounded semantic tree artifact and role/name assertions to the existing real-Chrome Device Panel acceptance without changing product behavior.

**Architecture:** A self-contained browser capture function is serialized into Chrome; Node-side validators and expectation presets consume the resulting `SemanticTreeV1`. The existing driver writes one tree per visual case/viewport and keeps all current screenshot, layout, keyboard, network, and interaction gates.

**Tech Stack:** JavaScript/Node built-ins, existing CDP driver and Rust/Chrome fixture server. No new dependency or runtime.

**Spec:** `docs/superpowers/specs/2026-11-29-device-panel-semantic-acceptance-design.md`

## Global Constraints

- No product route, authorization, audit, token, registry, or wire behavior change.
- Scope amendment (execution): the gate proved three product defects that could not be fixed from the
  test side — announced audit notes below the key-text floor, a device-wide absence claim in a
  Session view, and an unprovable claim for a requested-but-absent Session. The wave therefore also
  changed `device/device/src/panel_workspace.rs`, `device/device/src/panel.rs`, and
  `device/device/assets/panel-workspace.js` (note text and type size only), plus their unit tests.
  The spec and review record carry the same amendment; nothing else in the product moved.
- No raw terminal bytes, input values, URL queries, page contents, file contents, credentials, or environment in semantic artifacts.
- Capture fails closed; malformed or partial trees fail acceptance.
- Existing DOM ids/ARIA roles are preferred; add `data-semantic-id` only if a required region has no stable identity.
- Real Chrome remains a controlled ignored gate; CI runs only fast Node tests.
- Use `PATH=/home/zss/.cargo/bin:$PATH` and `--manifest-path device/Cargo.toml` for Cargo commands.

## Review Focus

- Sensitive data exclusion: terminal/input/pre/canvas text and URL queries never appear.
- Stable identity: ids are unique and parent references resolve; role/name fallback is deterministic.
- Selection truth: Session, tab, Follow current, disabled Files, and missing/unreadable/empty states are asserted semantically.
- Failure honesty: capture errors and malformed trees fail closed without echoing payloads.
- Integration: every existing visual case/viewport gets a tree artifact and no old gate is weakened.

---

### Task 1: Semantic tree capture, validator, and expectation presets

**Files:**
- Create: `scripts/device-ui-semantic.mjs`
- Create: `scripts/device-ui-semantic.test.mjs`

**Interfaces:**
- Produces self-contained `captureDeviceUiSemanticTree()`.
- Produces `checkDeviceUiSemanticTree(tree)` returning `{failures}`.
- Produces `assertDeviceUiSemanticTree(tree, expectation)` returning `{failures}`.
- Produces expectation presets for panel normal, Browser view, missing Session, unreadable audit, and empty audit.

- [ ] **Step 1: Write failing Node tests**

Cover valid tree parsing; duplicate ids; dangling parent ids; invalid role/name/live/level; forbidden keys (`value`, `textContent`, `href`, `query`, `token`, `terminal`); capture-error shape; and each expectation preset's required/forbidden semantic facts.

- [ ] **Step 2: Run tests and verify RED**

```bash
node --test scripts/device-ui-semantic.test.mjs
```

Expected: module-not-found or assertion failures before implementation.

- [ ] **Step 3: Implement capture**

Compute role, accessible name, selected/expanded/disabled/hidden/focusable/live/level, stable id, and parent id. Exclude sensitive subtrees and values; cap names; fail closed.

- [ ] **Step 4: Implement validator and expectation presets**

Validate exact schema keys, unique ids, parent references, bounded strings, closed vocabularies, and forbidden fields. Presets use role + accessible name and never raw selectors or payload text.

- [ ] **Step 5: Run tests GREEN**

Repeat Step 2. Expected: all tests pass.

- [ ] **Step 6: Commit**

```bash
git add scripts/device-ui-semantic.mjs scripts/device-ui-semantic.test.mjs
git commit -m "test(device): add semantic tree capture and checks"
```

### Task 2: Real-Chrome driver integration and CI

**Files:**
- Modify: `scripts/device-ui-browser.mjs`
- Modify: `.github/workflows/ci.yml`
- Modify: `scripts/device-ui-browser.test.mjs` only if driver helper unit coverage is needed
- Modify (scope amendment above): `device/device/src/panel_workspace.rs`, `device/device/src/panel.rs`,
  `device/device/assets/panel-workspace.js`, `scripts/panel-workspace.test.mjs`
- Test: `scripts/device-ui-semantic.test.mjs`, `scripts/device-ui-browser.test.mjs`, ignored `device_ui_browser_acceptance`

**Interfaces:**
- Consumes Task 1 capture/check/assert functions.
- Produces `<case>-<width>.semantic.json` for every visual case and viewport.
- Adds `entry.semanticTree` and semantic failures to existing case results.
- Adds semantic helper tests to the device UI CI Node command.

- [ ] **Step 1: Add failing driver assertions**

Before capture is wired, require semantic helper availability and add a focused test or acceptance assertion that a case cannot pass without a valid semantic artifact. Run the relevant Node test or controlled acceptance and verify RED.

- [ ] **Step 2: Wire capture into each visual case**

After navigation and before/after the existing snapshot, evaluate the serialized capture function, validate it, apply the case expectation, write the artifact, and attach its filename/failures to the case entry. Do not alter screenshot or layout behavior.

- [ ] **Step 3: Add semantic assertions for representative live interactions**

For Session selection, Browser tab, Follow current, missing/unreadable/empty states, capture and assert the tree at the settled state. Reuse existing interactions; do not add new product actions.

- [ ] **Step 4: Wire fast tests into CI**

Add `scripts/device-ui-semantic.test.mjs` to the existing device UI behavior regression command. Keep real Chrome ignored.

- [ ] **Step 5: Run focused and full verification**

```bash
node --test scripts/device-ui-semantic.test.mjs scripts/device-ui-browser.test.mjs scripts/device-ui-a11y.test.mjs scripts/device-terminal.test.mjs scripts/device-activity.test.mjs
node --test scripts/*.test.mjs
SUMMRISE_DEVICE_UI_OUT=/tmp/device-panel-semantic-v1 PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance
```

Expected: all Node tests pass; real Chrome driver exit 0; every visual case has a semantic artifact.

- [ ] **Step 6: Write evidence and commit**

Record artifact counts, representative semantic assertions, and any fixture-specific adjustments in `.superpowers/sdd/2026-11-29-device-panel-semantic-acceptance-v1/task-2-report.md`.

```bash
git add scripts/device-ui-browser.mjs scripts/device-ui-browser.test.mjs .github/workflows/ci.yml
git commit -m "test(device): enforce panel semantic acceptance"
```

## Self-Review

- Spec coverage: capture, validation, expectations, per-case artifacts, live-state assertions, and CI are all explicit.
- Privacy: forbidden subtrees/fields and fail-closed capture have direct tests.
- Compatibility: existing gates and product behavior remain unchanged.
- Proportion: V1 stops before declarative scripts, React consumption, and Browser sidecar work.
