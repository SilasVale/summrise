# S5 design baseline addendum — current IA and visual polish backlog

**Date:** 2026-12-05 (UTC). **Status:** documentation only — no UI code changed, nothing pushed.
**Scope:** docs-side addendum to the S5 baseline in
[`panel-s5-soft-card.md`](../../.superpowers/sdd/round36-release/panel-s5-soft-card.md),
[`design-system-s5.md`](../../.superpowers/sdd/round36-release/design-system-s5.md) and
[`console-s5-plan.md`](../../.superpowers/sdd/round36-release/console-s5-plan.md). Those files remain
the historical token spec; where they describe navigation, §1 below is authoritative. Evidence for
this addendum is the visual audit
[`s5-visual-audit.md`](../../.superpowers/sdd/round36-release/s5-visual-audit.md) (task-658 / R10-407,
sampled 2026-12-05), its measured data `s5-visual-audit-data.json` and screenshots under
`.superpowers/sdd/round36-release/s5-visual-audit-shots/`.

## 1. Current IA is authoritative (2026-12-05)

Lead decision, 2026-12-05 UTC: the navigation that is **shipped and user-approved** takes precedence
over the older S5 sample wording. The older phrase **Overview / Work / Live / Machine** in the S5
baseline is **superseded**; `Work` and `Live` are **legacy labels**, not missing destinations.

| Surface | Authoritative top-level IA | Implemented at | Evidence |
|---|---|---|---|
| Panel (flat rail + mobile tabbar) | **Overview / Activity / Terminal / Machine** | `device/device/src/panel.rs:1180-1184` | `4453e837` (feature, 2026-12-05), `d82620c5` (rendered-expectation migration, 2026-12-05); audit D1a + G1; [`review-panel-ia.md`](../../.superpowers/sdd/round36-release/review-panel-ia.md) verified the four destinations at 390/768/1280/2015 |
| Console (rail + mobile tabbar) | **Overview / Machines / Activity / Access / Device** (five entries, two groups) | `device/console/web/src/Rail.tsx:9-14`, `DEVICE_TABS:22` | `d82620c5`; audit D1b + G1. Machine sub-tabs are Terminal / Screen / Files / Runs / Tools / Memory / Machine |

- This IA was chosen after user feedback and is already implemented and gated; the audit's D1a/D1b
  "P1" classification describes a **documentation mismatch**, not a product defect to fix.
- CSS legacy keys (`work` / `live` icon keys at `device/device/src/panel.rs:264-266`) may be cleaned
  up later, separately; renaming them is not required by this baseline update and no UI code is
  touched here.
- The `Overview / Work / Live / Machine` strings in the 2.0.36 release notes and older S5 evidence
  records are historical facts about that release window and are left untouched; this section is the
  current IA reference for design and review.

## 2. Visual polish backlog (follow-up, P2)

Measured against S5 token literals; all `file:line` references are from deployed commit `d82620c5`
(as recorded in the audit; live CSS equivalents may differ on newer builds). These are **future
polish items**, not defects blocking the IA decision. No item below was implemented by this doc.

| ID | Surface | file:line | Current value / state | Target | Priority | Owner |
|---|---|---|---|---|---|---|
| B1 | panel | `device/device/src/panel.rs:171-199` vs `device/device/src/panel.rs:474-497` | Pre-S5 `:root` sheet remains `--bg:#f2f2f5`, `--line:#e6e6ea`, `--accent:#b4451f`, `--term-canvas:#1e1f22`, `--radius:10px`, old shadow; S5 wins only through the scoped `body.local-workspace` override under `prefers-color-scheme: light` | Promote S5 literals (`design-system-s5.md` §1) to `:root` defaults; keep scoped overrides only for dark mode; alias legacy keys instead of maintaining two value sets (audit D5 / G2) | P2 | panel |
| B2 | console | `device/console/web/src/s5-tokens.css` (`--shadow`; audit D6) / `panel-s5-soft-card.md:50` | Card shadow has the two ambient layers only; `inset 0 1px 0 rgba(255,255,255,.9)` is missing | Add the inset white top highlight to the card shadow so console matches panel | P2 | console |
| B3 | landing | `landing/public/assets/site.css:18` and `:94` (audit D7) | `.value-card` has no inset top highlight | Same `inset 0 1px 0 rgba(255,255,255,.9)` as the panel card token | P2 | landing |
| B4 | landing | `landing/public/assets/site.css:18` (audit D2) | `0 1px 2px rgba(17,17,26,.04), 0 8px 30px rgba(17,17,26,.06)` — contact layer is 1px/2px and layers are reversed | `0 8px 30px rgba(17,17,26,.06), 0 2px 8px rgba(17,17,26,.04)` (S5 dual ambient) | P2 | landing |
| B5 | landing | `landing/public/index.html:80` → `assets/panel-hero-redacted.png` (audit D3) | Hero product screenshot embeds a stale **black** terminal pane | Re-capture the hero with the light terminal surface used by current panel/console | P2 | landing |
| B6 | landing | `landing/public/assets/site.css:109` (audit D4) | `.code-window` uses `background: rgb(29,29,31)` with white text — a dark surface in the light scheme | Light surfaces in light mode (`#fff` / `#ececf0` hairline, `#1d1d1f` text) | P2 | landing |
| B7 | panel + console + landing | `device/device/src/panel.rs:171-199`; `device/console/web/src/tokens.css:40-43`; `landing/public/assets/site.css:23` (audit D8) | Body **13 / 14 / 16px**, h1 **22 / 28 / 36–52px**; no shared scale token (landing uses a marketing scale) | Document one shared scale/token set for app surfaces; keep landing's marketing h1 scale as an explicit, recorded exception | P2 | panel / console / landing |
| B8 | console | `device/console/web/src/s5-tokens.css:12-13`, `console-s5-plan.md` §2 (audit D9) | `--line-strong:#8e8e93`, `--faint:#6e6e73` vs S5 literals `#d9d9de` / `#8b8b90` | **Keep current values** — sanctioned accessibility exception, record it and do not "correct" it to the S5 literals | P2 (accepted) | console |

Path note: `device/console/web/src/s5-tokens.css` (B2/B8) is the deployed console's S5 overlay at
`d82620c5` (`git show d82620c5:device/console/web/src/s5-tokens.css`); it is not present in the older
docs-only checkout at HEAD, matching the audit's "live CSS" caveat. All line numbers above refer to
`d82620c5`, not to the current checkout.

Out of scope for this backlog: the landing footer third-party GitHub API 403 (audit D10, environment
dependent), the live-xterm ANSI contrast that could not be measured with an empty pty, and the
screenshot lazy-load capture artifact (audit "Unmeasurable / not claimed").

## 3. Recording / evidence

- Decision source: Lead ruling 2026-12-05 on task-676; implemented by panel commits `4453e837` and
  `d82620c5` (both dated 2026-12-05), expectation migration verified by `review-panel-ia.md`.
- Audit: [`s5-visual-audit.md`](../../.superpowers/sdd/round36-release/s5-visual-audit.md) §Deviation
  table D1–D9, §Global deviations G1–G6; raw `s5-visual-audit-data.json` and 24 PNGs under
  `.superpowers/sdd/round36-release/s5-visual-audit-shots/`.
- This file: `docs/design/design-ia-alignment.md` (docs-only writer scope; the S5 evidence tree is
  read-only here).
