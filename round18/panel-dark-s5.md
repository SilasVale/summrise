# Panel dark mode on the S5 baseline

Lane: design-system, summrise-product, worktree `r36-panel-dark-s5` from `origin/main`
(`2d997200`, branch `feat/r36-panel-dark-s5`). Scope: `device/device/src/panel.rs` dark sheet;
console kept single-light.

Contracts read: `.superpowers/sdd/round36-release/design-system-s5.md` (§0-§2, §7-§9) and
`.superpowers/sdd/round36-release/round18/s5-token-audit.md` (found in the host checkout; the
paths named in the task book resolve there, not in the repository tree).

## Findings

1. **Dark `--radius` fell back to A3's 10px.** `S5_DEVICE` sets `--radius:20px` in light, but the
   dark block only re-declared `--card-radius`, so `.ops-status`, `.ops-card`, `.ops-artifacts`,
   `details` and `#diagnostics` rendered 10px corners in dark vs 20px in light. The contract says
   radius is identical in both schemes and only shadow may change (§1 note after the dark block,
   §7 "两套主题下字号/间距/圆角/目标尺寸完全相同").
2. **A3 palette survived in the S5 dark workspace** instead of the contract's dark values:
   `--term-selection` (read by `panel-terminal.js` for xterm selection) was terracotta
   `rgba(255,157,115,.35)`; `--sidebar-focus` (sidebar focus outline, `device/ui/src/lib.rs:176`)
   was terracotta `#ff9d73`; plus `--bg/#1c1c1e`, `--panel/#2c2c2e`, hairlines `#3a3a3c/#545458`,
   `--faint/#98989f`, `--ok/#6ee7a0`, `--warn/#ffd60a`, `--danger/#ff9a8f`, the terminal canvas
   `#1e1f22`/ink `#d4d4d4` and the ANSI green/red/blue/yellow roles.
3. **Every dark override is inside a dark media block.** The sheet has exactly three
   `@media (prefers-color-scheme: dark)` blocks (MACOS_V2 `:root`, FINAL_S5 workspace, FINAL_P1
   component overrides); no dark-only value sits outside one, and no `data-theme`/class/JS
   switch exists (`color-scheme` is only `light` at `:root` and `dark` inside the dark block).
4. **Console is single-light by contract and unchanged**: `device/console/web/src` has no
   `prefers-color-scheme` block; `device/console/tests/tokens.rs` and `layoutContract.test.ts`
   assert its absence. No web file changed, so `build-web.sh --check` is not applicable.

## Fixes (dark block only; light is byte-identical)

In `FINAL_S5`'s `@media (prefers-color-scheme: dark)` scope:

- geometry: `--radius:var(--s5-card-radius)` (20px, same as light);
- contract colours: `--bg:#121214`, `--panel:#1c1c1f`, `--sidebar:#121214`,
  `--line/--line-soft:#343438`, `--line-strong:#48484e`, `--faint:#8e8e94`,
  `--ok:#5bd68f`, `--warn:#e0b357`, `--danger:#ff7a6e`, `--sidebar-focus:#f5f5f7`,
  `--shadow:0 8px 30px rgba(0,0,0,.32), 0 2px 8px rgba(0,0,0,.28), inset 0 1px 0 rgba(255,255,255,.06)`;
- terminal: `--term-bg/--term-canvas:#121214`, `--term-ink/--term-fg:#f5f5f7`,
  `--term-muted:#a1a1a6`, `--term-border:#343438`, `--term-selection:rgba(125,184,255,.22)`,
  `--term-green:#5bd68f`, `--term-red:#ff7a6e`, `--term-blue:#7db8ff`, `--term-yellow:#e0b357`.

Names with no S5 dark counterpart (`--panel-2/3`, segment, control, topbar, `--accent-solid/fg`,
bright ANSI) keep their A3 dark values; the brand mark is untouched.

## Tests

New: `panel::final_view_tests::s5_dark_layer_keeps_the_light_geometry_and_drops_the_a3_accents`
pins the light values (unchanged), the dark geometry parity, the contract dark token values, and
that no `#ff9d73`/`#ffb28e`/`rgba(255,157,115` remains in the dark accent/selection/focus tokens.

Acceptance (`device/` workspace):

- `cargo test -p summrise-device panel`: **224 passed, 3 failed, 1 ignored**. The 3 failures are
  the browser-environment tests `http::tests::panel_browser_api::*` ("chrome did not answer
  /json/version within 60000 ms" under this loaded host); the same 3 fail on the unmodified
  baseline (223 passed, 3 failed). No CSS test fails.
- `cargo fmt --check`: clean.

## PR / merge

**Blocked - no PR/merge sha.** `git push` to `origin` failed: `github.com:443` is unreachable
from this host (`curl https://github.com` times out; `api.github.com` answers 200, but pushing
needs github.com and there is no `gh` CLI here). The branch `feat/r36-panel-dark-s5` with the
commit stays in the worktree; push/PR/merge must be done where github.com is reachable.
