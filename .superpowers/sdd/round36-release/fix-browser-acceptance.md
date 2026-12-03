# R10-38 — browser acceptance regression (task-286)

Base: current `main` `d76d4ea7` (fetched; `origin/main` == `main`, so no rebase needed). CI run
47090962862 / job 144199466796 reported `device_ui_browser_acceptance` exit 1 at `ee7ce0a8`.

## Evidence sources

- CI artifact `/tmp/ui-art/driver.stdout.log`, `/tmp/ui-art/driver.stderr.log` (exit 1) and
  `/tmp/ui-art/device-ui-OoYXV5/results.json` (66 cases / 37 interactions).
- Local gate runs on CfT 159.0.8154.6 via `/tmp/chrome-cft159-nw.sh` (`--no-zygote`, headless):
  - baseline `d76d4ea7`: `/tmp/browser-acceptance-baseline/` (33/66 cases, 30/37 interactions pass);
  - after fixes 1/2/3: `/tmp/browser-acceptance-fix1|2|3/` and `run.log` beside them;
  - final: `/tmp/browser-acceptance-fix4/` (see `driver.stdout.log`, `results.json`, `driver.exit`).

## Root causes (per case)

1. `panel-workspace-keyboard-scroll` (CI detail `focused clipped region accessibility check failed`):
   `results.json` audit failure is `text-contrast 3.778` on the SSR-disabled `#term-close` —
   e231a0d3 added `.btn-tone-danger:disabled { ... opacity:.55 }`, which fades the label below the
   4.5:1 floor. On `d76d4ea7` the same gate also failed the whole-page DOM snapshot: V2 used
   `font-size:0` on `.local-nav-icon`, whose aria-hidden letter was measured as zero-sized text.
   The keyboard focus and `:focus-visible` assertions themselves passed; the failure was not a
   scroll-into-view defect.
2. `real-local-pty-marker-input-read-close` / `real-terminal-ended-read-retired-after-close-and-new-session`
   (CI details `PTY close status missing` / `ended terminal Close status missing`): e231a0d3
   disabled `#term-close` in `retireSession()` and re-enabled it only inside `open()`, which early
   returns when xterm is already mounted. After New, the live session therefore had a permanently
   disabled Close control: the gate click was a no-op and `#term-status` stayed `live`/`session ended`.
   The status text itself was correct when Close was actually clicked.
3. V2 visual language regressions found on current main: 11.5px/12px key text and 26-30px controls
   at 390px; hidden Activity filter label (lost accessible name, two semantic facts); muted tabs at
   4.262:1 on the segmented track; and `box-sizing:border-box` on `.term-host` let the last xterm row
   overflow its clipped host by 12px.

## Fixes

- `device/device/assets/panel-terminal.js`: `open()` sets `termClose.disabled = !session` before its
  early return, so every attach (not only the first xterm mount) re-enables Close; SSR still disables
  it for an empty machine, and `retireSession()` still disables it after close.
- `device/device/src/panel.rs`: removed the opacity fade on disabled buttons; V2 text floors
  (13px key / 12px metadata), 32px controls, visible Activity filter label, AA muted tabs,
  content-box terminal host, bounded-window caption at 13px; added a regression test
  `v2_compact_rhythm_still_meets_text_control_and_contrast_floors`.
- `scripts/device-ui-a11y.mjs`: skip aria-hidden and zero-sized decorative glyphs in the text audit.
  This is a measurement fix (they are not in the accessibility tree), not a threshold relaxation.
- `scripts/device-ui-browser.mjs`: bounded re-send of the real `End` key when Chrome coalesces it
  with the preceding scroll sequence; keeps the identical bottom invariant. Added bounded
  diagnostics for the diff and target-list failures. No case was deleted or weakened.

## Verification

- Parent-commit proof: gate on `e231a0d3^` = `dfe9b2b2` in its own worktree
  (`/tmp/browser-acceptance-parent-run/`): 66/66 cases pass, 36/37 interactions pass;
  `panel-workspace-keyboard-scroll`, `real-local-pty-marker-input-read-close` and
  `real-terminal-ended-read-retired-after-close-and-new-session` **all pass before e231a0d3**.
  The only failing interaction there is `panel-workspace-browser` with `options=[]` — the same
  failure and detail as on this branch, i.e. pre-existing on this host, not a regression here.
- Fixed branch (isolated `CARGO_TARGET_DIR=/tmp/browser-acceptance-target`, so the parent tree's
  binary cannot be reused): `/tmp/browser-acceptance-final2/` — 66/66 cases pass, 36/37
  interactions pass. All three target cases pass. The one remaining `panel-workspace-browser`
  failure is the real-browser target list served with `409 browser_stopped` after the preceding
  controlled Stop interaction; it reproduces unchanged on the parent commit, so it is a host
  browser-registry/CDP limitation rather than a panel regression. No case was removed or relaxed.
- Binary suite: the full `--bin summrise-device` run launches real Chrome in
  `capabilities::browser::tests` and `http::tests::panel_browser_api`; on this host those tests fail
  with the same `browser_stopped`/CDP limitation as the live browser interaction
  (`/tmp/browser-acceptance-binary-tests.log`, 5 failures before the run was stopped). The rest of
  the suite is run with those two host-dependent groups skipped:
  `/tmp/browser-acceptance-binary-final.log`: **1140 passed, 0 failed, 2 ignored, 43 filtered**.
  No failure is in panel, terminal or gate code. `cargo fmt --check` exits 0.
- `scripts/device-ui-a11y.test.mjs`: 18/18 pass (`/tmp/browser-acceptance-a11y-tests.log`).
  `scripts/device-ui-browser.test.mjs` needs a live CDP target per case and times out on this host;
  the real browser gate above is its acceptance evidence.
- Formatting: `/tmp/browser-acceptance-fmt.log`.
