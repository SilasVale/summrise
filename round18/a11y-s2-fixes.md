# A11y S2 fixes (round 18)

**Audit:** `.superpowers/sdd/round36-release/round18/a11y-static-audit.md` (origin/main @ `59088b86`), S2 rows 1-3.
**Branch:** `fix/r36-a11y-s2` from origin/main @ `2d997200`. **PR:** [#197](https://github.com/SilasVale/summrise/pull/197).

| Finding | Fix | Test proving it |
|---|---|---|
| 1. `Timeline.tsx` scroller: `aria-label` on a generic `<div>` is ignored, so the tab stop is unnamed | `role="group"` on `.ops-timeline-scroll` (label kept) | `Timeline.virtual.test.tsx` - "exposes the keyboard scroller as a named group, not an unnamed tab stop": asserts `role=group` and the accessible name |
| 2. `MachineMenu.tsx`: Escape closed `<details>` with focus inside and never restored the summary | `dismiss()` focuses the `summary` before removing `open`; Escape gated on `open` and stops propagation | `MachineMenu.test.tsx` - "returns focus to the summary when Escape closes the menu": asserts menu closed and `summary` focused |
| 3. `EvidenceInspector.tsx`: below 1024 px the modal closed without returning focus to its opener | opener remembered on open; effect cleanup focuses it back (only when still connected) | `EvidenceInspector.test.tsx` - "returns focus to the opener when the modal closes": asserts dialog gone and opener focused |

## Verification

- `cd device/console/web && npx vitest run src/Timeline.virtual.test.tsx src/MachineMenu.test.tsx src/EvidenceInspector.test.tsx` -> 3 files, 21 tests passed.
- `npx tsc --noEmit` -> rc 0.
- `./scripts/build-web.sh --check` -> rc 0 (dist rebuilt and committed).

Each test was written first and watched fail before the fix (RED: role missing / `toHaveFocus` on the summary / `toHaveFocus` on the opener).
