# Dark-mode contrast audit (A11y lane, round 18)

Lane: a11y, summrise-product. Worktree `.superpowers/worktrees/r44-dark-contrast`,
branch `fix/r44-dark-contrast` from `origin/main` `1dc574e0`.

## Scope and method

- Sources: `device/device/src/panel.rs` (all `@media (prefers-color-scheme: dark)`
  blocks), `device/console/web/src/tokens.css`, `device/console/web/src/app.css`.
- Script: `/tmp/dark-contrast.mjs` (node, no dependencies). It parses the CSS embedded in
  panel.rs's Rust raw strings, resolves the dark cascade for the theme layer
  (`:root` + `body.local-workspace`, light-only media blocks excluded, later declaration
  wins), composites `rgba()` fills over `--panel`/`--bg`, and computes the WCAG 2.1
  relative-luminance contrast ratio. Result: 105 dark tokens, 346 text/non-text pairs.
- Thresholds: 4.5:1 normal text, 3:1 large text and non-text (WCAG 1.4.3 / 1.4.11).

## Dark blocks audited

| Source | Lines | Content |
|---|---|---|
| `panel.rs` | 234-257 | `MACOS_V2` dark `:root` token swap (also the non-workspace surfaces' palette) |
| `panel.rs` | 521-550 | `FINAL_S5` dark `body.local-workspace` (the S5 contract's dark layer) |
| `panel.rs` | 759-766 | `FINAL_P1` dark component overrides (CTA paint, nav glyphs) |

`device/console/web/src` has **no dark block**: `tokens.css:3` declares
`color-scheme: light` only, `app.css` has no `prefers-color-scheme`/`data-theme` override,
and `layoutContract.test.ts:424` asserts that absence. The console is single-light by
contract, so there is nothing to audit there.

## Violations

| # | Pair | file:line | Current | Ratio | Threshold | Minimal fix | Decision |
|---|---|---|---|---|---|---|---|
| 1 | Primary-button hover label: `--accent-fg` on `--accent-hover` (`.button.primary:hover`, `form button:hover`, `.btn-primary:hover`, and the `!important` rule) | `panel.rs:533` tokens; rules `panel.rs:65`, `panel.rs:308` | `#f5f5f7` on `#f5f5f7` | **1.00:1** | 4.5 | `--accent-hover:#4a4a4c` (8.12:1) | **FIXED** (token-level, dark block only) |
| 2 | `--line-strong` as a control boundary on `--panel` / `--bg` (input, secondary button and chip borders) | `panel.rs:528`; usages `panel.rs:60,66,86,310,589,789` | `#48484e` on `#1c1c1f` / `#121214` | **1.87:1 / 2.06:1** | 3.0 | `#69696e` (3.11:1 on panel, 3.01:1 on `--input-bg #1f1f21`, 3.24:1 on bg) | **REPORTED** |
| 3 | `.statusbar .sep` separator glyph painted with `--line-strong` | `panel.rs:135` | `#48484e` on panel/bg | **1.87:1 / 2.06:1** | 4.5 (3.0 if treated as non-text) | same token as #2 | **REPORTED** |

Why #1 is fixed and #2/#3 are only reported:

- #1 is a contradiction, not a design choice: the hover fill becomes the same value as
  the label, so the label is invisible while hovering. The resting fill
  (`--accent-solid:#3a3a3c`) and the label pass at 10.42:1; only the hover fill was set to
  ink. `#4a4a4c` keeps a visibly lighter hover than the rest fill and measures 8.12:1.
- #2 is a documented contract value: `design-system-s5.md` §1 lists
  `--s5-hairline-strong:#48484e` in dark and §2 records it as "控件边（配合文字标签）",
  ~1.9:1. Raising it changes the S5 dark contract and the pinned assertion at
  `panel.rs:4933`, so it needs a design decision, not a silent audit edit.
- #3 is a decorative separator; it shares #2's token.

## Near threshold (passing, recorded for the next audit)

- `--muted` `#a1a1a6` on `--panel-2` `#3a3a3c` = **4.41:1**, just below AA. It occurs only
  when a settings row is open (`panel.rs:643` paints the summary `--panel-2` while
  `panel.rs:641` paints `.row-title small` `--muted`). The S5 contract's contrast table
  does not cover this pair; `#a3a3a8` would clear 4.5. Reported, not changed, because
  `--muted` was deliberately set by the S5 contract (and #207).
- Lowest terminal-palette pair: `--term-bright-magenta #c084fc` on `--term-canvas
  #121214` = 7.08:1. Every ANSI/ink role passes.
- `MACOS_V2` dark root spot checks: muted 5.42, faint 4.86, ink 12.80, accent-fg on
  accent-solid 6.85, ok 9.03, warn 9.87, danger 6.82 - all AA on `--panel #2c2c2e`.

## Change

`device/device/src/panel.rs:533` in the `FINAL_S5` dark block:
`--accent-hover:#f5f5f7` -> `--accent-hover:#4a4a4c`. Regression test
`s5_dark_primary_button_hover_keeps_aa_text_contrast` (TDD red first: 1.00:1).

## Tests

`device/` workspace, `cargo test -p summrise-device --bin summrise-device`:

- TDD red (`/tmp/red-dark-hover.log`): `s5_dark_primary_button_hover_keeps_aa_text_contrast`
  FAILED - `primary button hover text must reach AA: #f5f5f7 on #f5f5f7 = 1.00:1`.
- Green after the fix (`/tmp/green-dark-hover.log`): 1 passed, 0 failed.
- `panel::final_view_tests` module (`/tmp/final-view-tests.log`): 20 passed, 0 failed -
  the module that renders the S5 light/dark token layers.
- `cargo fmt --manifest-path device/Cargo.toml --all -- --check`: exit 0.

## PR / merge

**Blocked - no PR or merge.** Commit `d86f9290` stays on `fix/r44-dark-contrast` in this
worktree. `git push -u origin fix/r44-dark-contrast` times out (exit 124, `/tmp/push.log`):
`origin` is `https://github.com/SilasVale/summrise.git` and github.com is unreachable from
this host, so no PR can be opened and no CI can run. Push/PR/merge must happen where
github.com is reachable.
