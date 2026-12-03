# R10-177 — a11y gate extension wired into CI

## Scope and provenance
- Worktree `/tmp/a11y-ci-wirer`, branch `ci/a11y-gate-ext`, based on `origin/main` `681185e7`
  (`c74be770` + pending docs commit `docs: record the 2.0.37 release`). No push.
- Single writer on `.github/workflows/ci.yml` plus this new evidence file; the a11y scripts were
  left untouched (the extension is already present on main). No threshold was relaxed, no
  `continue-on-error` was added, and nothing is a comment-only change.

## What the extension needs
`efbf6a1a`'s extended checks (already on main) live in `scripts/device-ui-a11y.test.mjs`:
- `checkTerminalAnsiContrast` — ANSI light/dark roles >=4.5:1 on their terminal canvas;
- `checkDisabledTextContrast` — visible disabled text >=4.5:1;
- `checkCardRadiusParity` — identical card radius in light and dark;
- `checkHitAreas` — every interactive box >=32x32px;
plus three CDP capture cases launched through `captureInChrome`, which resolves `process.env.CHROME`
first and fails closed (`assert.ok(chrome)`, `assert.ok(existsSync(portFile))`) when no browser
launches. Source: `.superpowers/sdd/round36-release/implement-a11y-gate-extension.md`.

## Exact local command
```
CHROME=$HOME/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome \
  node --test scripts/device-ui-a11y.test.mjs
```
CfT 159 (Playwright `chromium-1255`) is required on this host; plain `node --test
scripts/device-ui-a11y.test.mjs` resolves `/usr/bin/google-chrome`, which cannot open a CDP
debugging port here, so the three CDP cases fail (`Chromium must publish its owned debugging port`).

## CI change
`.github/workflows/ci.yml`, device job: removed `scripts/device-ui-a11y.test.mjs` from the generic
"the device UI behavior regressions" step (which deliberately has no browser setup and no PATH
injection, per the 2.0.26/2.0.28 history in that comment block) and added a dedicated
fail-closed step immediately after it:

```yaml
      - name: the extended device UI a11y gate (real Chrome)
        timeout-minutes: 5
        env:
          CHROME: /usr/bin/google-chrome
        run: node --test scripts/device-ui-a11y.test.mjs
```

`CHROME` names the runner's preinstalled browser (the same binary the PATH candidates resolve;
`scripts/console-live-check.mjs:54` and `scripts/layout-gate.mjs:29` use that path), so no second
browser is installed. `node --test` exits non-zero on any failed case and there is no
`continue-on-error`, so a failing ANSI/disabled/radius/hit-area check fails the job.

## Verification
- Expanded command with CfT Chrome: `tests 25 / pass 25 / fail 0 / skipped 0`, exit 0 (twice).
- Plain command without `CHROME` on this host: exit 1, three CDP cases fail — the reason CI must
  set `CHROME` explicitly.
- `python3 -c "import yaml;yaml.safe_load(open('.github/workflows/ci.yml'))"` → exit 0.
- `node --check scripts/device-ui-a11y.mjs` and `node --check scripts/device-ui-a11y.test.mjs`
  → exit 0.
- `git diff --check` → no whitespace errors. Gate thresholds in the scripts are unchanged.
