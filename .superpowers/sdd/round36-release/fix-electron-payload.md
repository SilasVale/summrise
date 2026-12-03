# Fix: Electron payload drift (installer run 47205795481)

## Task

`task-418` / R10-171. Single writer: `electron-payload-fixer` on `device/desktop-electron`.
Base: fresh fetch of `origin/main` = `e8cfdcf551bb94c1916e8b92c6e3fec1bd2d532f`
(`git fetch origin main`; main checkout was at the stale `c000b2a1`).
Worktree: `/tmp/electron-payload-2037`, branch `fix/electron-payload-2037`. Commit only, no push.

## CI failure reproduced locally

`.github/workflows/installer.yml:176-190` ("build the Electron payload") runs:

```
cd device/desktop-electron
npm ci
npx tsc
cmp dist/main.js src/main.js
cmp dist/helper-host.js src/helper-host.js
node --test test/*.mjs
npm run dist -- --win dir
```

At the base commit, `npm ci` (online fallback; offline cache lacked `zip-stream@4.1.1`) then
`npx tsc` (TypeScript 5.9.3 from `package-lock.json`) reproduced the exact CI error:

```
dist/main.js src/main.js differ: char 3532, line 65   (cmp exit 1)
```

`cmp dist/helper-host.js src/helper-host.js` already passed.

## Root cause

This is **committed-source-JS vs compiled-TS drift**, not a stale committed `dist/`.

`device/desktop-electron/tsconfig.json` has `rootDir: "src"`, `outDir: "dist"`,
`include: ["src/**/*.ts"]`, so `npx tsc` regenerates the gitignored `dist/*.js` from `src/*.ts` on
every CI run (`dist/` is ignored by `device/desktop-electron/.gitignore`, and `git ls-files dist`
is empty — committing `dist/` cannot fix this because `tsc` overwrites it). The workflow's `cmp`
is an intentional gate that the **committed** `src/*.js` twins are byte-identical to `tsc` output.

Commit `952356ce` ("feat(desktop): give the window a platform-native custom title bar") hand-edited
the JS twins (`main.js`, `window-chrome.js`) instead of compiling them, and a later integration left
three committed JS files out of step with their TypeScript sources:

- `src/main.js` — import order (`window-chrome` before `path`) and a stale `window-controls:mode` comment.
- `src/browser-sessions.js` — `window-chrome` import placed before the `CDP_PORT` block.
- `src/window-chrome.js` — the committed "hand-maintained twin" lacked the compiler's `__importStar`
  helper, the `exports.*` assignments and the full typed-source comments (41 vs 90 generated lines).

Before the fix: `DIFF main.js`, `DIFF browser-sessions.js`, `DIFF window-chrome.js`;
`SAME embedded-slot.js`, `fallback-shell.js`, `helper-host.js`, `preload.js`.

## Fix

Regenerated the three drifted committed JS files from the exact `tsc` output (copied
`dist/{main,browser-sessions,window-chrome}.js` over `src/`). No TypeScript, workflow, package.json
or product logic was changed. Note: the task's nominal write scope named `dist/`, but `dist/` is a
gitignored build output; the only committable fix is the committed `src/*.js` twins that the workflow
actually compares.

Files changed:

- `device/desktop-electron/src/main.js`
- `device/desktop-electron/src/browser-sessions.js`
- `device/desktop-electron/src/window-chrome.js`

## Verification (all in `/tmp/electron-payload-2037/device/desktop-electron`)

From a clean `rm -rf dist && npx tsc`:

- `npx tsc` — exit 0
- `cmp dist/main.js src/main.js` — exit 0
- `cmp dist/helper-host.js src/helper-host.js` — exit 0
- all 7 generated `dist/*.js` byte-identical to their `src/*.js` twins
- `npm test` — **120 tests, 120 pass, 0 fail** (exit 0)
- `npm run typecheck` (`tsc --noEmit`) — exit 0

## Outcome

Commit `fix(desktop): rebuild the Electron payload for 2.0.37` on branch
`fix/electron-payload-2037` (from `e8cfdcf5`). Not pushed.
