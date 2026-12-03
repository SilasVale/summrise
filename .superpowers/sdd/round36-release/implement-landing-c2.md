# Landing C2 — social card and real redacted hero capture

Worktree `.superpowers/worktrees/landing-c2`, branch `feat/landing-c2`, based on the rebased
`feat/landing-v2` tip `4ac4a4d4`. Single writer on `landing/` (plus this evidence file and its
two screenshots). No push.

## What changed

1. **Social card regenerated.** `landing/og.html` now uses the page's S5 tokens (white paper,
   ink primary, hairline rules, 20px radius, no A3 warm plane or orange accent), the current
   hero copy and unchanged logo SVG. `landing/render-og.sh` renders it with an isolated Chrome
   profile and removes the old output first (Chrome's `--screenshot` does not overwrite).
   `public/assets/og.png` = 1200x630, 73001 bytes, sha256 `df82cfe1071b…`.
   `index.html` keeps `og:image` at `/assets/og.png`, adds `og:image:alt` and `twitter:image`,
   and aligns `og:description` with the hero lede.
2. **Hero image is now a reproducible real, redacted capture.**
   `landing/capture-hero.sh` renders the real device panel offline with the product's own
   `render_panel_for_review` test (the same renderer as `scripts/panel-preview.sh`), copies the
   panel assets, calls `redact-panel.mjs`, serves on loopback and screenshots the redacted page
   at 1155x778. `redact-panel.mjs` replaces the fixture console token, binary digest, loopback
   port, token file path and bearer placeholder, injects an explicit S5 preview skin (tokens
   only — no markup, copy or behaviour change), and fails closed on four residual
   secret-shaped patterns. The hero now points at `assets/panel-hero-redacted.png`, is labelled
   `Redacted capture` / `Real panel render · redacted · Local workspace — this machine`, and the
   zh dictionary follows the renamed keys. The stale illustrative PNG was removed.
   Capture sha256: `4bfb5742d05d…`, 1155x778, 77287 bytes.
3. **README** documents both pipelines, their prerequisites and the fallback (if the toolchain
   or Chrome is missing, keep the labelled capture — never substitute a mock).

## Gate and evidence

- `node landing/check.mjs` → exit 0:
  `landing: ok — 91 strings in two languages, 22 ids, all anchors and assets resolve, 12 contrast pairs >= 4.5:1`.
- Rendered previews: `landing-c2-og.png` (1200x630) and `landing-c2-hero.png` (1280x900),
  both in this directory.
- Real-panel render: `SUMMRISE_PANEL_DIR=… cargo test -p summrise-device --bin summrise-device -- --ignored render_panel_for_review` → `1 passed` in 0.08s after a fresh 4m12s compile.
- Redaction log: `redact-panel: redacted console token, binary digest, MCP port, token file path, Bearer placeholder; wrote …/panel/panel.html`.
- No push. Commit: the single commit at the tip of `feat/landing-c2` (`git log -1 --format=%H`).

## Correction of the inherited "CSS TODO" claim — recorded precisely

The inherited "CSS TODO" claim (attributed to `implement-landing-v2.md`) is inaccurate and is
not repeated here. That file does not exist in this branch or any reachable ref: `git log --all
--name-only -- '*.md'` has no `implement-landing-*` path, and `.superpowers/sdd/round36-release/`
at `4ac4a4d4` contained only `ci-fixes.md`, `fix-browser-acceptance.md` and
`fix-main-ci-315df1a4.md`. The delivered tree has no CSS TODO: S5 tokens are implemented in
`landing/public/assets/site.css:1-19`, and the gate measures all 12 text pairs at >= 4.5:1.
The only stale CSS-adjacent note was the A3 comment in `og.html` ("Root renders the final
1200x630 asset after the current UI is approved"), now replaced by the regenerated card.

## Capture boundary / blocker record

A real capture **was** made offline, so the "keep the labelled illustrative image" fallback was
not needed. Its precise boundary: the panel comes from the product renderer with fixture data
(no live console login, no machine secrets), and the S5 skin is a presentational override so the
capture shares the landing page's visual language. Tooling note: `/usr/bin/google-chrome` (148)
hung on `--screenshot` here; the capture and previews used
`/home/zss/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome` (overridable via `CHROME=`).
