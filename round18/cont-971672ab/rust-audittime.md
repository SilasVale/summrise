# Rust化跟进 — auditTime.ts 的本地 grouped 副本消除，统一走 format wasm

- Worktree: `/home/zss/wt-rust-audittime`, branch `refactor/audittime-grouped`, from `main` @ `3cb5e17f`
  (this report rides in the same single commit as the change; the commit hash is the branch tip).
- Scope held: this task only, no subagents, no MCP/device calls, commit without push.
- Origin: `round18/cont-971672ab/rust-format-age.md` noted (observed, untouched there) that
  `device/console/web/src/auditTime.ts` carried its own local `grouped` copy duplicating the
  already-ported `format_grouped` wasm export.

## Change (one file of logic)

`device/console/web/src/auditTime.ts`:

- Deleted the local copy verbatim:

  ```ts
  function grouped(count: number): string {
    return String(count).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  }
  ```

- `auditTime.ts` now imports the public spelling from `./format`
  (`format.ts`'s `grouped` → `logic.ts`'s `grouped` → wasm `format_grouped`), the same public API
  `SystemPage.tsx` already uses. No new export, no wasm change, no `logic.ts` change: the seam
  already existed, auditTime was the last holdout on the regex.
- The three call sites are unchanged textually and now resolve to the wasm spelling:
  `records(count)`, `matchClause` (`matched`/`drawn`), and `rangeSentence`'s scan-bound clause
  (`scan_limit ?? 50_000`). All three only ever receive non-negative integer counts.
- No import cycle: `format.ts` imports `logic.ts` only; nothing in that chain imports
  `auditTime.ts`. `auditTime`'s other importers (`AuditTable.tsx`, `activityMerge.ts`,
  `surface-link.ts`, `App.tsx`) are untouched.

## Why behavior is equivalent (no new oracle needed)

- The deleted local formula is character-for-character the oracle in the rust-format-age dual-run
  suite (`src/formatAgeWasm.test.ts`, "grouped dual-run"): `String(n)` + the
  `/\B(?=(\d{3})+(?!\d))/g` comma regex, asserted equal to the wasm `grouped` over integers,
  fractions and extremes (`0`, `999`, `1000`, `50_000`, `1_234_567`, `9_007_199_254_740_991`,
  negatives, `1234.5`, `1234567.89`, `1e21`, `1e-7`, `5e-324`, `NaN`, `±Infinity`) — all grouped
  boundaries pass there, and that suite is re-run green below through the same `format.ts` export
  auditTime now calls.
- auditTime's own sentences are covered by `src/auditTime.test.ts` (15 tests), including the
  grouped spellings `1,000 records` and `50,000-record scan bound` — now produced by the wasm path.

## Verification (all in the worktree, exit codes read)

- `npx tsc --noEmit` equivalent: `npm run typecheck` in `device/console/web` — exit 0.
- Targeted vitest: `src/auditTime.test.ts` (15) + `src/format.test.ts` (25) +
  `src/formatAgeWasm.test.ts` (17) — **57 passed**, exit 0.
- Full web vitest: `npm test` — **2593 passed, 144 files**, exit 0.
- Dist rebuilt: `npm run build` — exit 0 (`dist/index.html 1,459.27 kB`, gzip 420.61 kB),
  committed with the source change.
- `scripts/build-web.sh --check` — pre-commit run exits 1 with "the committed page is stale —
  commit device/console/web/dist/index.html" (expected: it compares against the committed dist);
  re-run after the commit — **exit 0**, working tree clean afterwards.

## Files

- `device/console/web/src/auditTime.ts` (local `grouped` deleted; imports `grouped` from `./format`)
- `device/console/web/dist/index.html` (rebuilt page, committed per this task)
- this report

Out of scope, noted not touched: `RunsPage.tsx` carries a similar local `grouped` helper; it was
not named in this task and is left for its own lane.

verdict:DONE
