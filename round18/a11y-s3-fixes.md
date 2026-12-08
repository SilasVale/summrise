# A11y S3 fixes (r36 a11y lane, branch `fix/r36-a11y-s3`)

Base: `origin/main` @ `2d997200`. The referenced `round18/a11y-static-audit.md` was not present on any
shared checkout when this lane ran, so each finding was reconciled against the base tree by matching
the reported file, line and defect class.

## Source fixes

| File | Finding | Fix |
| --- | --- | --- |
| `device/console/web/src/FrameAnchor.tsx:51` | `aria-selected` on a plain `<button>` | `aria-pressed` (comment updated) |
| `device/console/web/src/FrameAnchor.tsx:81` | `aria-selected` on a plain `<button>` | `aria-pressed` |
| `device/console/web/src/TypedCard.tsx:186` | `aria-selected` on a plain `<button>` | `aria-pressed` (comment updated) |
| `device/console/web/src/HomePage.tsx:866` | `aria-label` on a generic `div` | added `role="group"` |
| `device/console/web/src/MachineMenu.tsx:83` | `aria-label` on a generic `div` | added `role="group"` |
| `device/console/web/src/TerminalWorkspace.tsx:699` | `aria-label` on a `p` | removed the redundant label; the visible "Goal" text names it |
| `device/console/web/src/App.tsx:1639` | `aria-label` on a generic breadcrumb `div` | added `role="navigation"` |
| `device/console/web/src/FilesPage.tsx:565` | action note without a live role | added `role="status"` |

The audit named `App.tsx:1613`, but on `origin/main` that line is `OpsWorkspaceLive`'s `machine`
prop; the only `aria-label`-without-role element in that file is the `workspace-breadcrumb` div
(line 1639), which is the element fixed.

## Tests updated to the exact new attributes (not loosened)

- `FrameAnchor.test.tsx`: `aria-selected="true"` -> `aria-pressed="true"`; the
  `data-active-frame="true"` and `not aria-current` assertions are kept.
- `TypedCard.test.tsx`: `aria-selected="true"` -> `aria-pressed="true"`; `[aria-current]` null
  assertion kept.

## Verification

- `cd device/console/web && npx vitest run src/FrameAnchor.test.tsx src/TypedCard.test.tsx
  src/HomePage.test.tsx src/MachineMenu.test.tsx src/TerminalWorkspace.test.tsx
  src/FilesPage.test.tsx src/App.test.tsx src/a11y-guards.test.ts`
  -> 8 files passed, 366 tests passed.
- `cd device/console/web && npx tsc --noEmit` -> exit 0.
- `scripts/build-web.sh --check` -> exit 0 (after committing the rebuilt
  `device/console/web/dist/index.html`).

## Merge note

`git fetch origin` could not reach github.com from this host (connect timeout), so the work is
committed locally on `fix/r36-a11y-s3`; push/PR/merge needs a host with network access.
