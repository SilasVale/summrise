# Activity Contract V1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Extract the device workspace projection into a pure, versioned Rust contract with deterministic shared fixtures, profile adapters, and TypeScript types while preserving every current route, DOM hook, authorization boundary, and visible behavior.

**Architecture:** Add a pure `activity_contract` module inside `summrise-device`; map token-bearing `PanelFacts` into a minimal serializable `WorkspaceFactsV1` adapter input; keep HTTP/MCP/audit policy above the contract. Add language-neutral schema/fixtures and a TypeScript runtime guard. Existing panel and Activity wrappers remain compatibility adapters.

**Tech Stack:** Rust/serde/serde_json, existing Axum/Maud panel, TypeScript/Vitest, Node built-in filesystem assertions. No new runtime dependency, Cargo crate, WASM artifact, or framework.

**Spec:** `docs/superpowers/specs/2026-11-29-rune-inspired-architecture-assessment.md`

## Global Constraints

- Additive wire changes only: `schema_version`, event `source_boot`, and event `key`; no existing field is renamed or removed.
- Device event identity is `(source_boot, call_id)`; serialized key is `"{source_boot}:{call_id}"`.
- The pure contract imports only its allowlisted safe `std` modules plus `serde`/`serde_json`; no `crate::`, `super::`, Maud, Axum, Tokio, chrono, registry, token, audit, filesystem, network, process, environment, or wall-clock access.
- Time display is injected through `TimeFormatter`; fixtures provide fixed labels and never depend on host timezone.
- Workspace and Activity retain their different Browser group and refused/failed mappings through explicit profile adapters.
- Loopback, panel token, MCP authorization, transaction admission, audit-before-dispatch, target ownership, and file confinement remain unchanged and outside the contract.
- No console visual or interaction change; no React component consumes the contract in this plan.
- Use `PATH=/home/zss/.cargo/bin:$PATH` and `--manifest-path device/Cargo.toml` for Cargo commands.

## Review Focus

- Call ids repeat after restart: v1 keys include boot identity, duplicate keys are rejected, and panel reconciliation uses `data-event-key`.
- Browser/refusal semantics differ by profile: separate fixtures prove Workspace `browser/refused` and Activity `other/failed`.
- Token-bearing `PanelFacts` must not enter the pure module: a serializable minimal DTO is the only input and a source import test rejects policy/credential modules.
- Local-time strings must be deterministic: injected formatter and fixed fixture labels produce identical output under any host timezone.
- Nested arrays and impure imports must be validated: schema supports `items`/`prefixItems`, and the combined canonical fixture/import checker uses a positive allowlist with deny fixtures.

---

### Task 1: Pure Rust activity contract and canonical fixtures

**Files:**
- Create: `device/device/src/activity_contract.rs`
- Modify: `device/device/src/main.rs:20-48`
- Create: `device/activity-contract/v1/fixtures/manifest.json`
- Create: `device/activity-contract/v1/fixtures/workspace-browser-refused.json`
- Create: `device/activity-contract/v1/fixtures/activity-browser-refused.json`
- Create: `device/activity-contract/v1/fixtures/workspace-browser-failed.json`
- Create: `device/activity-contract/v1/fixtures/activity-browser-failed.json`
- Create: `device/activity-contract/v1/fixtures/workspace-terminal-refused.json`
- Create: `device/activity-contract/v1/fixtures/activity-terminal-refused.json`
- Create: `device/activity-contract/v1/fixtures/workspace-empty-unreadable.json`
- Create: `device/activity-contract/v1/fixtures/workspace-running-update.json`
- Create: `device/activity-contract/v1/fixtures/activity-unknown-tool.json`
- Test: `device/device/src/activity_contract.rs` `#[cfg(test)] mod tests`

**Interfaces:**
- Produces `WorkspaceFactsV1`, `WorkspaceQueryV1`, `SessionFactsV1`, `TxnFactV1`, `AuditLineV1`, `WorkspaceViewV1`, `WorkspaceEventV1`, `ActivityRowV1`, `CanonicalActivityRecordV1`, `ResourceGroup`, `CallStatus`, `TimeFormatter`.
- Produces `select_session(&[SessionFactsV1], &[TxnFactV1], Option<&str>) -> Option<String>`.
- Produces `project(&WorkspaceFactsV1, &WorkspaceQueryV1, &dyn TimeFormatter) -> WorkspaceViewV1`.
- Produces `WorkspaceProfileAdapter` and `ActivityProfileAdapter` pure functions from `CanonicalActivityRecordV1` to contract-owned `WorkspaceEventV1` and `ActivityRowV1` mirror DTOs; Task 4 maps `ActivityRowV1` into the existing transcript row without importing it into the pure module.

- [ ] **Step 1: Write failing Rust contract tests**

Add tests named:

- `select_session_preserves_explicit_live_working_newest_and_unknown_precedence`
- `project_emits_boot_scoped_keys_and_preserves_running_update_identity`
- `workspace_and_activity_adapters_preserve_browser_and_refusal_mappings`
- `project_uses_injected_time_labels_and_never_reads_host_time`
- `project_distinguishes_empty_unreadable_machine_missing_and_truncated`

Assert exact fixture values from the spec, including `key == "{source_boot}:{call_id}"`, Workspace Browser `browser/refused`, Activity Browser `other/failed`, and fixed `time` labels.

- [ ] **Step 2: Run the new tests and verify RED**

Run:

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device activity_contract::tests
```

Expected: compile/test failure because `activity_contract` does not exist.

- [ ] **Step 3: Implement the pure DTOs, enums, formatter, selection, projection, and profile adapters**

Create `activity_contract.rs` with only the allowed imports. Keep the existing workspace field names and add `schema_version`, event `source_boot`, and event `key`. Define canonical records separately from legacy adapter outputs. Do not call existing `panel`/`activity` modules.

- [ ] **Step 4: Add the canonical fixture manifest and nine fixture files**

The manifest lists every fixture, profile, input path, expected output path or inline expected object, and `time_labels`. Fixtures contain no token, real device id, personal path, terminal payload, or live host data.

- [ ] **Step 5: Register the module and run the contract tests GREEN**

Add `mod activity_contract;` to `main.rs`; run the Step 2 command. Expected: all contract tests pass.

- [ ] **Step 6: Commit**

```bash
git add device/device/src/activity_contract.rs device/device/src/main.rs device/activity-contract/v1/fixtures
git commit -m "feat(device): add pure activity contract v1"
```

### Task 2: Schema, fixture checker, and source import guard

**Files:**
- Create: `device/activity-contract/v1/workspace.schema.json`
- Create: `device/activity-contract/v1/activity.schema.json`
- Create: `device/activity-contract/README.md`
- Create: `scripts/check-activity-contract.mjs`
- Create: `scripts/check-activity-contract.test.mjs`
- Test: `scripts/check-activity-contract.test.mjs`

**Interfaces:**
- Consumes Task 1 manifest/fixtures and DTO field names.
- Produces `node scripts/check-activity-contract.mjs` exit 0 for canonical fixtures and nonzero for malformed identity, enum, count, cap, nested array, time-label, or adapter-output cases.
- Produces the canonical `node scripts/check-activity-contract.mjs` fixture/schema/consistency/source-import gate over `device/activity-contract/v1` and `device/device/src/activity_contract.rs`; the separate import script is not retained.
- Wires the combined gate and `scripts/check-activity-contract.test.mjs` into the device CI job before cache/build/compilation, retaining the architecture and UI behavior gates.

- [ ] **Step 1: Write failing Node checker tests**

Add tests proving:

- valid manifest and all fixtures pass;
- duplicate `(source_boot, call_id)` keys fail;
- invalid status/group/schema version fail;
- count/truncation/cap inconsistency fails;
- missing fixed time label fails;
- wrong Workspace/Activity adapter output fails;
- invalid nested Session, transaction, audit, and event array elements fail;
- `items: false` and `prefixItems` behavior is enforced;
- `std::fs`, `std::net`, `std::process`, `std::env`, wall-clock types, `crate::`, and `super::` imports fail;
- allowlisted safe `std`, `self`, `serde`, and `serde_json` imports pass.

- [ ] **Step 2: Run Node tests and verify RED**

Run:

```bash
node --test scripts/check-activity-contract.test.mjs
```

Expected: fail because the checker does not exist.

- [ ] **Step 3: Implement the dependency-free schema checker and fixture loader**

Support the exact schema subset used by `workspace.schema.json`, including `type`, `properties`, `required`, `additionalProperties`, `enum`, `const`, `minimum`, `maximum`, `minItems`, `maxItems`, `items`, `prefixItems`, and `items: false`. Load the manifest with `readFileSync`; assert its compiled fixture list exactly matches the files on disk.

- [ ] **Step 4: Implement the positive source import guard in the combined checker**

Parse import/use lines with a small allowlist. Reject every `crate::`/`super::` path and every non-allowlisted `std` module; deny reader/writer helpers, source/file inclusion macros, and `#[path]` attributes after comment/literal stripping and whitespace normalization. Keep the checker in `scripts/`, not in the pure module.

- [ ] **Step 5: Write the schema and contract README**

Document v1 identity, profile mappings, deterministic time, additive compatibility, fixture commands, and the fact that this directory is data rather than a Cargo crate.

- [ ] **Step 6: Run Node tests GREEN**

Run the Step 2 command. Expected: all checker tests pass.

- [ ] **Step 7: Wire the canonical gate into CI and verify workflow order**

Add `node scripts/check-activity-contract.mjs` and `node --test scripts/check-activity-contract.test.mjs` to the device job before cache/build/compilation. Parse the workflow and assert both steps precede the cache and Cargo steps while the architecture and UI behavior gates remain. Expected: all checker tests and the workflow assertion pass.

- [ ] **Step 8: Commit**

```bash
git add device/activity-contract scripts/check-activity-contract.mjs scripts/check-activity-contract.test.mjs .github/workflows/ci.yml
git commit -m "test(device): enforce activity contract fixtures and purity"
```

### Task 3: Device Workspace adapter integration

**Files:**
- Modify: `device/device/src/panel.rs:329-361,943-981`
- Modify: `device/device/src/panel_workspace.rs:53-103,210-355,524-675`
- Modify: `device/device/src/http.rs:776-805`
- Modify: `device/device/assets/panel-workspace.js:129-220`
- Test: `device/device/src/panel_workspace.rs` tests, `device/device/src/http.rs` workspace tests, `scripts/device-ui-browser.test.mjs`

**Interfaces:**
- Consumes Task 1 `WorkspaceFactsV1`, `WorkspaceQueryV1`, `project`, `select_session`, and `TimeFormatter`.
- Produces a device adapter from `PanelFacts` to `WorkspaceFactsV1` that excludes `panel_token` and all machine-management fields.
- Produces `/api/panel/workspace` JSON with additive `schema_version`, event `source_boot`, and event `key`.
- Produces SSR `data-event-key` while retaining `data-event-id`.

- [ ] **Step 1: Write failing adapter and route tests**

Add tests asserting:

- token-bearing `PanelFacts` maps to a minimal DTO with no token/path/enrollment fields;
- unknown explicit Session still selects nothing;
- boot-scoped event key is present and stable across running→failed updates;
- existing workspace JSON fields and HTML hooks remain;
- Browser reconciliation uses `data-event-key` and retains one row per key.

- [ ] **Step 2: Run focused tests and verify RED**

Run:

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device panel_workspace::tests
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device http::tests::panel_workspace_api
node --test scripts/device-ui-browser.test.mjs
```

Expected: new assertions fail before adapter/wire changes.

- [ ] **Step 3: Implement the DTO adapter and production formatter**

Keep `PanelFacts` unchanged. Add a private adapter in `panel.rs` or `panel_workspace.rs` that copies only the minimal fields. Implement `PanelTimeFormatter` around existing `panel::local_at`; pass it into the pure `project`.

- [ ] **Step 4: Delegate workspace projection and add additive wire/DOM fields**

Make `panel_workspace::project` a compatibility wrapper. Take `source_boot` from existing `AppState.boot`. Add `schema_version`, `source_boot`, and `key` to serialized events; add `data-event-key` to SSR rows; update JS reconciliation to key by `data-event-key` with `data-event-id` retained as metadata.

- [ ] **Step 5: Run focused tests GREEN**

Repeat Step 2. Expected: all pass with no existing snapshot changes beyond approved additive fields/hooks.

- [ ] **Step 6: Commit**

```bash
git add device/device/src/panel.rs device/device/src/panel_workspace.rs device/device/src/http.rs device/device/assets/panel-workspace.js scripts/device-ui-browser.test.mjs
git commit -m "refactor(device): route workspace through activity contract"
```

### Task 4: Activity transcript compatibility adapter

**Files:**
- Modify: `device/device/src/activity.rs:535-1051`
- Modify: `device/device/src/panel.rs:943-981` only if a shared pairing wrapper is needed
- Test: `device/device/src/activity.rs` tests and Task 1 Activity profile fixtures

**Interfaces:**
- Consumes Task 1 `CanonicalActivityRecordV1` and `ActivityProfileAdapter`.
- Produces existing `ActivityRow` values with unchanged Browser `other` grouping and ended-denial `failed` status.
- Keeps turns, receipts, orphan ends, caller/transport fields, and boot/sequence paging in `activity.rs`.

- [ ] **Step 1: Write failing compatibility tests**

Add assertions that the same canonical Browser denial produces Workspace `browser/refused` and Activity `other/failed`, while Activity retains `decision`, `transport`, bounded args/outcome, error kind, run id, duration, UTC started spelling, verb, caller, turn, receipt, and orphan-end behavior.

- [ ] **Step 2: Run Activity tests and verify RED**

Run:

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device activity::tests
```

Expected: adapter integration assertions fail before delegation.

- [ ] **Step 3: Route row construction through the shared adapter**

Use the pure adapter only for canonical status/group/summary primitives. Keep transcript-specific assembly and paging in `activity.rs`; do not change the Activity wire or DOM vocabulary.

- [ ] **Step 4: Run Activity tests GREEN**

Repeat Step 2. Expected: all existing and new Activity tests pass.

- [ ] **Step 5: Commit**

```bash
git add device/device/src/activity.rs device/device/src/panel.rs
git commit -m "refactor(device): preserve Activity profile semantics"
```

### Task 5: TypeScript contract guard and full verification

**Files:**
- Create: `device/console/web/src/activityContract.ts`
- Create: `device/console/web/src/activityContract.test.ts`
- Modify: `docs/superpowers/reviews/2026-11-29-activity-contract-v1.md`
- Test: `device/console/web/src/activityContract.test.ts`

**Interfaces:**
- Consumes Task 2 manifest/fixtures and Task 1 v1 field names.
- Produces TypeScript v1 types and `parseWorkspaceViewV1(value: unknown): WorkspaceViewV1`.
- No fetch, React, authorization, or projection duplication.

- [ ] **Step 1: Write failing TypeScript guard tests**

Load the same manifest/fixtures with `readFileSync`. Assert every canonical Workspace fixture parses; malformed schema version, key/boot identity, status/group enum, nested Session/event, count/cap, and missing attribution fail. Include a no-token/no-personal-path assertion over fixture text.

- [ ] **Step 2: Run TypeScript tests and verify RED**

Run:

```bash
npm --prefix device/console/web test -- --run activityContract.test.ts
```

Expected: fail because the guard does not exist.

- [ ] **Step 3: Implement types and runtime guard**

Mirror the Rust DTO field names and closed enums. Validate identity, arrays, counts, cap, and optional attribution without adding a schema library.

- [ ] **Step 4: Run TypeScript tests GREEN**

Repeat Step 2. Expected: all guard tests pass.

- [ ] **Step 5: Run full verification**

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo fmt --manifest-path device/Cargo.toml --all -- --check
PATH=/home/zss/.cargo/bin:$PATH cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device
node scripts/check-activity-contract.mjs
node --test scripts/check-activity-contract.test.mjs scripts/device-ui-browser.test.mjs scripts/device-terminal.test.mjs
npm --prefix device/console/web test
npm --prefix device/console/web run typecheck
npm --prefix device/console/web run build
scripts/build-web.sh --check
npm --prefix device/console/web run gate:browser
node scripts/check-architecture.mjs
dir=$(mktemp -d)
SUMMRISE_PANEL_DIR="$dir" PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored render_panel_for_review
CHROME=/usr/bin/google-chrome-stable node scripts/layout-gate.mjs "$dir" 390 1280
SUMMRISE_DEVICE_UI_OUT=/tmp/device-panel-activity-contract-v1 PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance
```

Expected: every command exits 0; real Chrome acceptance records driver exit 0.

- [ ] **Step 6: Write the review note and commit**

Record exact commands/results, additive wire fields, profile compatibility, security boundaries, and evidence paths in `docs/superpowers/reviews/2026-11-29-activity-contract-v1.md`.

```bash
git add device/console/web/src/activityContract.ts device/console/web/src/activityContract.test.ts docs/superpowers/reviews/2026-11-29-activity-contract-v1.md
git commit -m "feat(console): add activity contract v1 guard"
```

## Self-Review

- Spec coverage: Tasks 1–5 cover pure projection, deterministic fixtures, schema/import enforcement, device Workspace integration, Activity compatibility, and TypeScript guard.
- Step scan: every implementation step names the file, interface, and proving test; no task requires a new runtime dependency or visible product change.
- Type consistency: v1 field names and `(source_boot, call_id)` identity are shared across Rust, schema, fixtures, DOM, and TypeScript.
- Review Focus: boot identity, profile mapping, token exclusion, deterministic time, nested arrays, and import purity each have explicit failing tests.
- Proportion: the plan defines boundaries and acceptance, not implementation bodies.
