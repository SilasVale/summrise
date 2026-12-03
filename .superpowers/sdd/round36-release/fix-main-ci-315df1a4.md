# Fix main CI `315df1a4` (run `47115637870`)

Worktree: `.superpowers/worktrees/main-ci-fix-315df1a4` (branch `fix/main-ci-315df1a4`, based on `main` = `315df1a4`). Single writer; no push.

## A. "the device panel fits the window" — 390px spill

Baseline (`/tmp/main-ci-baseline-gate.log`, after `SUMMRISE_PANEL_DIR=/tmp/panel-ci-baseline cargo test ... -- --ignored render_panel_for_review`):

```
FAIL panel-empty.html @390: spill=body.app local-work.pace by 434
FAIL panel-fresh.html @390: spill=body.app local-work.pace by 434
FAIL panel-workspace-bounded-long.html @390: spill=body.app local-work.pace by 7669
FAIL panel-workspace-machine.html @390: spill=body.app local-work.pace by 529
FAIL panel-workspace-working.html @390: spill=body.app local-work.pace by 579
FAIL panel.html @390: spill=body.app local-work.pace by 445
6 pages x 390/1280 -> 6 failure(s)
```

Root cause: commit `60630ea9` added `body.local-workspace { display:flex; flex-direction:column; height:100vh }` for the status bar, but `.local-workspace-body { flex:1 0 auto; min-height:0 }` cannot shrink; its content (`min-height:100vh` plus the menu) extends below the fixed-height parent, which the gate's spill rule detects. Fix in the same mobile media query (`device/device/src/panel.rs:337-341`): `flex:1 1 auto; min-height:0; overflow:auto` makes the column the single scroll box; `.statusbar { position:sticky; bottom:0; z-index:10 }` keeps the footer pinned; the sticky menu stays a sibling above the flex parent; desktop (`min-width:901px`) is untouched.

Baseline note: `/usr/bin/google-chrome` (148) would not open a debugging port here (gate exit 2, `the browser never opened its debugging port`), so both baseline and after gates used `CHROME=/home/zss/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome`.

## B. "the page's suite" — console layout contract

Baseline (`/tmp/main-ci-baseline-console.log`): `FAIL src/layoutContract.test.ts > A3 light layout contract > uses the canonical prefix in Console and the current Device source chain`, `AssertionError: expected '//! The device's own panel, rendered…' to contain '"{COMPONENTS}{}"'`; `Test Files 1 failed | 86 passed (87)`, `Tests 1 failed | 1443 passed (1444)` (5 extra vitest worker timeouts under the verbose reporter). Failing assertion: `device/console/web/src/layoutContract.test.ts:343`. Source line at baseline: `device/device/src/panel.rs:458` = `"{COMPONENTS}{}{MACOS_V2}{MACOS_V2_LAYOUT}"`.

Root cause: V2 inlined all four format placeholders in one literal, removing the exact canonical prefix the console contract reads. Fix without editing the test: build `let base = format!("{COMPONENTS}{}", panel_workspace::WORKSPACE_COMPONENTS);` then `summrise_ui::style(&format!("{base}{MACOS_V2}{MACOS_V2_LAYOUT}"))`. Cascade order, V2 token uniqueness and the `css.ends_with(MACOS_V2_LAYOUT)` test are unchanged.

## Diff

`git diff --stat`: `device/device/src/panel.rs | 19 ++++++++++++++----` (1 file). Changes: mobile `.local-workspace-body` flex/overflow + sticky `.statusbar`; two regression assertions in `panel::tests::the_workspace_shell_anchors_the_status_strip_at_the_viewport_bottom`; canonical-prefix `style_sheet()` reassembly. No console source or test changed.

## Verification (fresh runs after the fix)

- Gate: `/tmp/main-ci-after-render.log` render exit 0; `/tmp/main-ci-after-gate.log`: `6 pages x 390/1280 -> 0 failure(s)`, gate exit 0.
- Console: `/tmp/main-ci-after-console.log`: `Test Files 92 passed (92)`, `Tests 1907 passed (1907)`, exit 0.
- Rust: `/tmp/main-ci-after-rust-tests.log`: `test result: ok. 44 passed; 0 failed; 1 ignored`, including `the_v2_tokens_are_the_last_word_in_the_sheet` and the status-bar test; exit 0.
- Format: `/tmp/main-ci-after-fmt.log`: `cargo fmt --all -- --check` exit 0.
- Scroll/footer CDP check: `/tmp/main-ci-after-scroll-check.log` (script `/tmp/check-panel-scroll.mjs`). At 390: `colOverflowY:"auto"`, `scrollables:["div.local-workspace-body"]` only, `menuTop:0`, `barBottom:900` both before and after `scrollTop = 300` (footer pinned, one scroll box). At 1280: `colOverflowY:"visible"`, `scrollables:[]` (no second scrollbar on desktop).
