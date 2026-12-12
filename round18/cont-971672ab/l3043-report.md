# L3043 — Global MonitorChip + optional browser Notification

- Worktree: `/home/zss/wt-l3043` from main `8e3da2aa`, branch `feat/monitor-chip-l3043` (exclusive, this lane only; no subagents derived, no MCP/device tools used)
- Scope: `device/console/web` only. No new backend, no new tool call — reuses existing sources.

## Changes

| File | Change |
|---|---|
| `device/console/web/src/MonitorChip.tsx` (new) | Global status chip: aggregates `monitor.list` via existing `monitorApi.readMonitors(grant)` (30 s poll, generation-guarded, skipped when no machine chosen or fleet says offline) plus the caller-handed running-call count from the existing live feed. States: loading / no machine / machine offline / monitor unavailable (keeps last counts on re-read failure) / no watches / not probed (`upNow: null` is never drawn as down) / `N up` (chip-ok) / `N up · M down` (chip-bad). Click opens Device → Machine (existing full watch list). Pure `aggregateMonitors` exported. |
| `device/console/web/src/browserNotify.ts` (new) | Permission-gated notifications, default off: stored opt-in marker only, `requestPermission` reachable only from the chip's Alerts toggle click, firing requires opt-in **and** current `granted`, all storage/permission reads fail closed to off/unsupported. |
| `device/console/web/src/MonitorChip.test.tsx` (new) | 7 tests: aggregation buckets, counts + running suffix, down tone + click-to-open, not-probed wording, offline/no-grant does not fetch, read-failure wording, alerts default-off + permission asked only on toggle click + stored on/off. |
| `device/console/web/src/browserNotify.test.ts` (new) | 4 tests: default-off preference semantics, throwing storage fails closed, fire gate (enabled × granted only, unsupported never fires). |
| `device/console/web/src/App.tsx` | Topbar wiring: `<MonitorChip grant={chosen grant} online={chosen.online} runningCount={live.running filtered to chosen device} onOpen={Device/Machine} />` beside the account menu. |
| `device/console/web/src/app.css` | Minimal `.monitor-chip-wrap` / notify-toggle styles reusing the existing `.chip` vocabulary. |

Notification firing rule: only a watch that **newly** goes down after the first successful read
fires (first read sets the baseline — a service already down at page load is drawn on the chip,
not re-alerted).

## Verification (in `/home/zss/wt-l3043/device/console/web`; `node_modules` symlinked from the main checkout, git-ignored — no install, no network)

- `npx tsc --noEmit` → `EXIT=0`
- `npx vitest run src/MonitorChip.test.tsx src/browserNotify.test.ts` → `2 passed, 11 tests passed, EXIT=0`
- `npx vitest run src/App.test.tsx` → `130 passed, EXIT=0` (topbar wiring regression check)
- No build run; `device/console/web/dist` untouched (`git status` clean there). Commit made, not pushed.

## Evidence

- New files and diff are in the `feat/monitor-chip-l3043` commit on top of `8e3da2aa`.
- Chip states and the alerts gate are asserted by the two new test files above.

verdict:DONE
