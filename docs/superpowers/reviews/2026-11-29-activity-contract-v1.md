# Activity Contract V1 review

Date: 2026-11-29
Base: `f2c927bf74bea2c1ac4a312c79c077f3e1b08229`
Scope: Task 5 only — TypeScript v1 types/runtime guard, canonical-fixture tests, and the complete first-slice verification matrix.

## Changes

- Added [activityContract.ts](<../../../device/console/web/src/activityContract.ts>) with TypeScript mirrors of the Rust v1 DTOs and closed `ResourceGroup` / `CallStatus` vocabularies.
- Added `parseWorkspaceViewV1(value: unknown): WorkspaceViewV1` and the nested `parseWorkspaceEventV1` guard. The event guard is exported so Workspace adapter fixtures can be checked directly rather than wrapped in an artificial view.
- Added [activityContract.test.ts](<../../../device/console/web/src/activityContract.test.ts>): canonical manifest/file-set equality, every Workspace projection and adapter payload, malformed identity/enums/nested arrays/counts/cap/attribution, sparse arrays, duplicate keys, and token/personal-path exclusion.
- The guard returns the original validated object. It does not fetch, render React, authorize, project, format time, infer attribution, or copy data.
- Two gate-exposed prior test defects were fixed without runtime changes:
  - [layoutContract.test.ts](<../../../device/console/web/src/layoutContract.test.ts>) now checks the current `summrise_ui::style(&format!(...))` source chain, including `COMPONENTS` and workspace components, instead of a stale pre-`dceafdd4` spelling.
  - [http.rs](<../../../device/device/src/http.rs>) waits up to two seconds for the exact closed target to disappear from the Browser registry's unfiltered target list before the Browser API test retries the close. A Session-filtered list is insufficient because ownership is removed before Chrome's target list settles.

## Contract and compatibility

- Workspace v1 remains additive: `schema_version`, `WorkspaceEventV1.source_boot`, and `WorkspaceEventV1.key`. No existing field is renamed or removed.
- Event identity is validated as non-empty `source_boot` plus exact `"{source_boot}:{id}"`; duplicate keys are rejected. Every event in one WorkspaceView must share one boot. Repeated numeric ids under different boots remain valid across separate snapshots.
- `session` and `txn` are required nullable fields. Omission or a non-string value fails; explicit `null` remains missing attribution. The guard never substitutes Machine or Session ownership.
- Closed groups are `terminal | browser | files | runs | other`; closed statuses are `running | ok | failed | refused | unknown`.
- Whole-window counts may exceed the returned page only when `truncated` is true; otherwise `counts.calls === events.length`. Failure/refusal totals include every returned failed/refused event, and `failures + refusals <= calls`. The event page is capped at 50.
- Machine work cannot contain Session-attributed events. A selected Session must exist in `sessions`, event attribution must match it, duplicate Session ids fail, and missing-Session/unreadable-audit views must have empty events and zero counts.
- Workspace profile semantics remain `browser/refused`; the separate Activity profile remains `other/failed` with its original decision. Task 5 adds no adapter mapping or projection logic.
- Numeric DTO fields accept non-negative safe JavaScript integers, avoiding silent precision loss in boot/call identity. This is an intentional cross-language boundary difference: TypeScript rejects integers above `Number.MAX_SAFE_INTEGER` (`2^53 - 1`), while Rust `u64`/`usize` fields and the JSON schemas' non-negative `integer` definition accept larger values. Deferred-minor cleanup documents the difference and does not expand runtime scope or change either validator.

## Security boundaries

- No fetch, React, authorization, audit, registry, credential, environment, filesystem, or wall-clock behavior was added to the runtime guard.
- Unknown root/Session/event/count fields are rejected, including a `panel_token` mutation test.
- Fixture text is checked for panel-token/bearer credentials and personal `/home`, `/Users`, or Windows user-profile paths.
- Existing loopback, panel-token, MCP authorization, transaction admission, audit-before-dispatch, target ownership, terminal lifecycle, and file confinement remain outside this change and passed their existing gates.
- No package or Cargo dependency changed.

## TDD evidence

1. Wrote the canonical-fixture guard tests first. `npm --prefix device/console/web test -- --run activityContract.test.ts` failed because `./activityContract` did not exist ([RED log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-red.log>)).
2. Implemented the minimal types/guard; the retained focused GREEN log records 65/65 after self-review added sparse-array coverage ([GREEN log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-green.log>)).
3. The sparse Session case was observed failing before traversal changed from `forEach` to `entries`; event traversal changed to `Array.from` so holes cannot skip validation ([sparse RED log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-sparse-red.log>)).
4. The pre-existing layout assertion was observed red in the clean baseline, then corrected and passed 33/33 ([baseline log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-baseline-web.log>), [focused GREEN](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-baseline-layout-green.log>)).
5. The Browser API close race was observed twice in full parallel device runs, passed alone, and was fixed test-only; two consecutive full device runs then passed 973/973.
6. Review fix round 1 added one failing mixed-boot test ([RED](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix1-red.log>)), two failing count/truncation tests ([RED](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix2-red-corrected.log>)), and eight failing view-invariant tests ([RED](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix3-red.log>)). Each fix then passed its focused suite: 66/66, 68/68, and 76/76. The Browser settlement regression now waits for explicit unfiltered target absence and passes its focused Rust test ([log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix4-browser-focused.log>)).

## Final gate results

All commands ran from `/home/zss/summrise-product/.superpowers/worktrees/device-panel-ai-workspace`.

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo fmt --manifest-path device/Cargo.toml --all -- --check
```

Exit 0. [Log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-cargo-fmt.log>)

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings
```

Exit 0. [Log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-cargo-clippy.log>)

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device
```

Exit 0 on two consecutive final runs; each primary binary reported `973 passed; 0 failed; 2 ignored`. [Run 1](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-cargo-test.log>) · [Run 2](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-cargo-test-run2.log>)

```bash
node scripts/check-activity-contract.mjs
```

Exit 0: `activity contract: 9 fixtures and production imports passed`. [Log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final-contract-check.log>)

```bash
node --test scripts/check-activity-contract.test.mjs scripts/device-ui-browser.test.mjs scripts/device-terminal.test.mjs
```

Exit 0: 115 tests, 115 pass, 0 fail. [Log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final-node-tests.log>)

```bash
npm --prefix device/console/web test
```

Exit 0: 89 files, 1,842 tests passed. [Latest full-web log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix-round1-web.log>)

```bash
npm --prefix device/console/web run typecheck
```

Exit 0. [Final log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final3-typecheck.log>)

```bash
npm --prefix device/console/web run build
```

Exit 0; Vite built the single-file console bundle. [Log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-web-build.log>)

```bash
scripts/build-web.sh --check
```

Exit 0; embedded console logic and generated bundle check passed. [Log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-build-web-check.log>)

```bash
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome-stable npm --prefix device/console/web run gate:browser
```

Exit 0: `PASS — 281 steps`, marker echoed, stale cursor refused once, one limited read, stream resumed. Screenshots: `/tmp/console-browser-gate-1753327-1795947027451`. [Log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-console-browser.log>)

```bash
node scripts/check-architecture.mjs
```

Exit 0: 16 packages, 27 dependency edges, 0 upward. [Log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final-architecture.log>)

```bash
dir=$(mktemp -d)
SUMMRISE_PANEL_DIR="$dir" PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored render_panel_for_review
CHROME=/usr/bin/google-chrome-stable node scripts/layout-gate.mjs "$dir" 390 1280
```

Both exit 0. Final `dir=/tmp/tmp.6PHcjKYddR`; layout reported `6 pages x 390/1280 -> 0 failure(s)`. [Render log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-panel-render.log>) · [Layout log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-layout-gate.log>)

```bash
SUMMRISE_DEVICE_UI_OUT=/tmp/device-panel-activity-contract-v1 PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance
```

Exit 0: 1 acceptance test passed in 89.56 s. The driver recorded 60 cases and 32 interactions passing; [driver.exit](</tmp/device-panel-activity-contract-v1/driver.exit>) is `0`. Evidence: `/tmp/device-panel-activity-contract-v1/device-ui-yMjmDg`. [Cargo log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-final2-device-chrome-acceptance.log>) · [Driver summary](</tmp/device-panel-activity-contract-v1/driver.stdout.log>)

## Review fix round 1 covering verification

- `npm --prefix device/console/web test -- --run activityContract.test.ts`: exit 0, 76/76 ([log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix-round1-focused.log>)).
- `npm --prefix device/console/web run typecheck`: exit 0 ([log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix-round1-typecheck.log>)).
- `npm --prefix device/console/web test`: exit 0, 89 files / 1,842 tests ([log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix-round1-web.log>)).
- `PATH=/home/zss/.cargo/bin:$PATH cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings`: exit 0 ([log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix-round1-clippy.log>)).
- `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device`: exit 0, primary binary 973 passed / 0 failed / 2 ignored ([log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix-round1-device.log>)).
- `SUMMRISE_DEVICE_UI_OUT=/tmp/device-panel-activity-contract-v1 PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance`: exit 0, 1 passed in 88.00 s; driver 60 cases / 32 interactions passed and `driver.exit` is `0` ([Cargo log](<../../../.superpowers/sdd/2026-11-29-activity-contract-v1/task-5-fix-round1-chrome.log>), [driver summary](</tmp/device-panel-activity-contract-v1/driver.stdout.log>)). Evidence: `/tmp/device-panel-activity-contract-v1/device-ui-rTIh37`.

## Self-review and concerns

- Author self-review only; no subagent was dispatched, per Task 5 instructions.
- No Critical or Important findings remain. No new deferred minor was introduced.
- The guard's exact-object validation intentionally follows `workspace.schema.json`'s `additionalProperties: false`. Deferred-minor cleanup closes Session `state` to `created | idle | working | closed | unknown` in the schema and TypeScript guard; the Rust projection currently derives `created`, `idle`, `working`, or `closed`, while `unknown` remains accepted contract vocabulary.
- The bare console browser command initially found no default Playwright Chromium. The gate's documented `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` was set to the installed `/usr/bin/google-chrome-stable`; no browser was downloaded.
- The full device suite initially exposed the pre-existing Chrome target-list test race twice. Review round 1 tightened the test-only settlement to explicit unfiltered target absence; the full device suite and real Chrome acceptance pass. Production Browser behavior was not changed.
- All four Important review findings are addressed with focused RED→GREEN evidence. The two Task 5 Minors are addressed separately by the deferred-minor cleanup; this historical fix-round evidence is otherwise unchanged.
- Evidence logs and browser artifacts are local gitignored/temporary files; the source, tests, and this review are committed.
