# Integrate: 2.0.37 Electron payload fix into main (task-419 / R10-172)

## Scope

Single git writer: `integrator-2037-electron`. Push to `main` authorized; **no tag**.

- Base: `origin/main` = `e8cfdcf551bb94c1916e8b92c6e3fec1bd2d532f` (local ref and task agree).
- Cherry-picked: `c8adad144a2cae2c00f34ccbc7bd92e395970508`
  (`fix/electron-payload-2037` in `/tmp/electron-payload-2037`, parent = the base above).
- Integration worktree: `/tmp/integrate-2037-electron`, branch `integrate/2.0.37-electron`.
- Cherry-pick result: `2ab1c7c32897b9687fe1b23cbb756d1a05495785`
  `fix(desktop): rebuild the Electron payload for 2.0.37`.

The payload commit regenerates the three drifted committed JS twins from their TypeScript sources:
`src/main.js`, `src/browser-sessions.js`, `src/window-chrome.js`. No product logic, TS source,
workflow or package.json was changed by the cherry-pick.

## Integrity

- `git diff --check HEAD^ HEAD` — exit 0 (no whitespace errors).
- Worktree clean after build (the regenerated `dist/` is gitignored).

## Verification (`/tmp/integrate-2037-electron/device/desktop-electron`)

Toolchain: node v24.21.0, npm 11.19.0, TypeScript 5.9.3 (`node_modules` installed with `npm ci`
for the same `package-lock.json`; copied from the payload worktree to avoid a second online install).

- Clean build `rm -rf dist && npx tsc` — exit 0.
- Generated `dist/*.js` byte-identical to committed `src/*.js` twins (all **7**, per
  `.github/workflows/installer.yml:176-190`; the workflow's explicit `cmp` gates are lines 186-187):
  `browser-sessions.js`, `embedded-slot.js`, `fallback-shell.js`, `helper-host.js`, `main.js`,
  `preload.js`, `window-chrome.js` — 7/7 `SAME`, 0 `DIFF`.
- `npm test` (`node --test test/*.mjs`) — **120 tests, 120 pass, 0 fail**, exit 0.
- `npm run typecheck` (`tsc --noEmit`) — exit 0.

Raw command output: `/tmp/integrate-2037-electron-verify.log`.

## Push / remote

Direct `git ls-remote`/push to `https://github.com/SilasVale/summrise.git` fails with
`GnuTLS recv error (-110): The TLS connection was non-properly terminated`, so the push uses
`scripts/push-via-relay.sh HEAD:main` (Oracle tailnet SOCKS relay) and the remote main is verified
through the same relay. No tag was created. Final SHA and remote verification are recorded in the
`task-419` completion and the integrating agent's report.
