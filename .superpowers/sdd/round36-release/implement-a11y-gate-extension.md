# R10-79 — a11y gate extension (ANSI / disabled / radius / hit area)

## Scope and provenance
- Worktree `.superpowers/worktrees/a11y-gate-extension`, branch `feat/a11y-gate-extension`, based on main `5a26fced`.
- Single writer on `scripts/device-ui-a11y.mjs` and `scripts/device-ui-a11y.test.mjs`; no push, no product CSS/panel change.
- New exported API in `scripts/device-ui-a11y.mjs`:
  - `captureA11yExtensionSnapshot()` — serialized browser capture; reads the **same 16 xterm ANSI roles panel-terminal.js hands xterm** from computed CSS custom properties (body tokens first, `:root` fallback), the terminal canvas (`--term-bg`/`--term-canvas`), visible disabled text paint, card corner radii and interactive hit boxes. Excludes the intentionally clipped `a.device-skip`.
  - `checkTerminalAnsiContrast(pair)` — each captured ANSI role must be >=4.5:1 on its scheme's terminal background (`#ffffff` light, `#1e1f22` dark by default). Failures `terminal-ansi-contrast` / `terminal-ansi-paint`.
  - `checkDisabledTextContrast(pair)` — every visible disabled text sample >=4.5:1 (`disabled-text-contrast` / `disabled-text-contrast-unmeasured`). Absent samples are vacuous, not a failure.
  - `checkCardRadiusParity(pair)` — identical card radius in light and dark (`card-radius-parity` / `card-radius-evidence`).
  - `checkHitAreas(pair)` — every interactive box >=32x32px (`hit-area` / `hit-area-evidence`).
  - `checkA11yExtension(pair, options)` — reusable aggregate; `checkDeviceUiSnapshot` also merges it automatically when a snapshot carries `a11yExtension`.
  - Every check fails closed on missing/malformed evidence (`a11y-extension-snapshot`, `options`); diagnostics only contain selectors and numbers, never captured text.

## Tests
`CHROME=$HOME/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome node --test scripts/device-ui-a11y.test.mjs`
→ **25 tests, 25 pass, 0 fail** (`/tmp/a11y-test-chrome.log`). The default `google-chrome` on this host cannot start; CfT 159 is required for the three CDP tests.
Six new cases: positive fixture; a bad ANSI color in each scheme plus missing/unsupported paint; disabled text below threshold plus unsupported paint; light/dark radius mismatch and absent evidence; 31px width and 20px height hit boxes; fail-closed malformed pair and invalid options. The Chromium case proves the capture serializes and reads computed tokens (`--term-red`, `--term-bg`).

## Baseline method (current rendered panel)
1. Render with the existing ignored test (main worktree): `PATH=$HOME/.cargo/bin:$PATH SUMMRISE_PANEL_DIR=/tmp/main-a11y-render cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored render_panel_for_review` → 1 passed (`/tmp/main-a11y-render.log`). Final-panel used the surviving SSR Overview from `/tmp/final-panel-views/view-overview.html` (HEAD `5d1e68e0`, `--card-radius:20px` in both schemes).
2. Read-only static shim (`/tmp/a11y_shim.py`, adapted from `/tmp/fpv_server.py`): serves SSR HTML and maps `/panel/<asset>` to each branch's `device/device/assets`; no product code touched and no `/api/*`.
3. CDP driver (`/tmp/a11y_baseline.mjs`, adapted from `captureInChrome` in the test file): CfT 159, 1155x778, `Emulation.setEmulatedMedia` `prefers-color-scheme=light|dark`, evaluates the serialized capture twice, then runs `checkA11yExtension` in Node. Raw output: `/tmp/a11y-baseline-main.json`, `/tmp/a11y-baseline-final.json`.

| | main `5a26fced` | final-panel `5d1e68e0` |
|---|---|---|
| ANSI roles / canvas (light) | 16 / `#1e1f22` | 16 / `#fff` |
| ANSI roles / canvas (dark) | 16 / `#161618` | 16 / `#1e1f22` |
| min ANSI contrast (light / dark) | **1.537** / 5.750 | 4.716 / 6.237 |
| disabled text samples / min contrast | 1 / **4.412** | 0 / n/a (vacuous) |
| card radii measured | **0** (no card component) | 6, `20px` in both schemes |
| hit areas / min dimension | 34 / **13px** | 9 / 32px |
| failures | **24** (9 ANSI, 1 disabled, 2 radius, 12 hit) | **0** |

Current main fails exactly where the final-panel branch fixes it: bright palette painted on a light canvas (red 2.775, green 1.537, yellow 1.946, blue 1.945, magenta 1.947, cyan 1.771), dark disabled text 4.412, no measurable card radius, and small targets (13x13 checkboxes, 27.9px nav links, 16.5px footer link). Final-panel's body-scoped light/dark tokens, `--disabled-fg`, `--card-radius` and `min-height:34px` nav make all four checks pass.

## CI wiring (later, not done here)
`.github/workflows/ci.yml:59` runs `node --test ... scripts/device-ui-a11y.test.mjs`; unit coverage lands there automatically. For the rendered-page gate: render the panel with the ignored test, serve it with the static shim, capture both schemes with `captureA11yExtensionSnapshot` (CDP `Emulation.setEmulatedMedia`), and pass `{ light, dark }` to `checkA11yExtension`; fail the step on `failures.length > 0`. Equivalently, attach that pair as `snapshot.a11yExtension` in `scripts/device-ui-browser.mjs` (imports the helper at line 1071) — `checkDeviceUiSnapshot` now merges the extension automatically when the field is present. Do not enable the rendered gate on main until the panel branch carrying the fixes is the gate's source.
