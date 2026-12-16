# UX quality bar — "Apple-grade detail"

**Status:** normative standard for every UI lane and gate. **Scope:** the device panel,
the operator page (`device/console-page/web`), the landing page, and any surface that renders product copy.
This document states **goals**; it does not assert that the goals are already met.
Where the product currently violates a standard, the violation is recorded in
§7 "Goals vs current" and is explicitly labelled a defect — never "done".

Every standard has an ID, an automated assertion suggestion (selector / threshold /
width), and a gate-coverage marking:

- **COVERED** — an existing committed gate already asserts this (state which).
- **PARTIAL** — a gate asserts a weaker form, or only on fixtures/static pages.
- **TO ADD** — no committed gate asserts this; the assertion is a proposal.

Gate legend: **layout** = `scripts/layout-gate.mjs` (`layout-gate.mjs` header),
**a11y** = `scripts/device-ui-a11y.mjs` + its CI step "the extended device UI a11y
gate (real Chrome)", **accept** = `scripts/device-ui-browser.mjs` browser-acceptance
CDP step, **browser** = `device/console-page/web/scripts/browser-gate.mjs`.

## Evidence base

All findings and thresholds below are drawn from the read-only audits in
`.superpowers/sdd/round36-release/`:

- `ux-audit-panel-deep.md` — deep panel walk at 1280/390/2015, prioritized P0–P2
  findings and interaction probes (version contradiction, inert mode buttons,
  duplicate nav, raw JSON/temp paths, target sizes, `window.confirm`, hardcoded
  counts, "Running" repetition).
- `ux-copy-audit.md` — terminology table, conflicts (incl. `Enrol`/`Enroll`),
  voice/tone proposal.
- `ux-interaction-a11y.md` — real-Chrome Tab/dialog/drawer/focus walk, verified-good
  list and findings F1–F5 (target sizes, `aria-current`, inert mode feedback,
  disabled cursor).
- `ux-responsive-matrix.md` — 288 measured cells at widths 320/390/768/1024/1280/
  1440/1920/2015, codes `D/O/P/V/X/T/I`, and the exact proposed gate assertions
  §"Machine-checkable invariants" (rules 1–10) and "What the current gate misses".
- `a11y-coverage-audit.md` — coverage matrix showing the a11y step runs on
  *fixtures*, not the rendered panel; 32px not 40px tier; no RTL; focus/motion/zoom/
  keyboard live in the separate accept step.
- Supporting: `sitewide-design-audit.md`, `visual-audit-final.md`,
  `panel-current-visual-audit.md`, `console-a11y-audit.md`.

---

## 1. Principles

| ID | Principle | Operational meaning (what "done" looks like) |
|---|---|---|
| PR-1 | Single source of truth | One value per fact (identity, version, channel, health, scope, counts). Every surface renders it or links to the owning surface; no surface re-derives or contradicts it. |
| PR-2 | Clear hierarchy | Every page has exactly one `h1` naming the page. Empty states are secondary content, not the `h1`. The first screen answers the three questions in §2 within 3 seconds. |
| PR-3 | Immediate feedback | Every control confirms the user's action in-place and within one frame budget: pressed state moves, a `role=status` announcement fires, loading → success/failure resolves. An unavailable action says why. |
| PR-4 | Honest states | A control that cannot act does not look like a button (static label, or disabled with a reason). Absence vocabulary is fixed (§5). No `dev build` claims a release channel it did not earn. |
| PR-5 | Consistency | One noun per concept, one label per destination, one nav model per breakpoint, one status strip. No four spellings of one state, no two nav surfaces showing the same links. |
| PR-6 | Accessibility | Visible focus and a sane Tab order on every interactive element; ≥40px touch targets; focus-trapped dialogs/drawers with Escape; one `aria-current`; reduced-motion and forced-colors honoured. |
| PR-7 | Performance | First screen answers in ≤3s (PR-2); no layout thrash, no state that never resolves; loading states are honest and bounded. |
| PR-8 | Craft | Semantic empty-state glyphs, readable measure (no orphaned one-word lines), aligned/dense tables, no raw codes/paths/JSON in product copy, no one-character-per-line text at any width. |

---

## 2. Page-level checklist

| ID | Standard (goal) | Automated assertion suggestion | Gate coverage |
|---|---|---|---|
| PG-1 | First screen answers within 3s: **what machine is this, what is running, do I need to act**. One identity/health/scope strip owns the answer. | DOM: exactly one element matching the status-strip selector exists and contains machine id + feed state + action count; text content present at first paint (`PerformanceObserver`/first-contentful-paint ≤3s). Widths 390/1280. | **TO ADD** (no gate asserts first-screen content or timing). |
| PG-2 | Empty state = **one sentence + one next step** control. Never an orphan sentence or a bare square glyph. | Per empty-state container (`#workspace-empty`, `.ops-empty`, `.final-empty`, browser/evidence empties): assert one `<p>` sentence + one focusable action link/button; `getClientRects()` line count ≤2 and paragraph width ≥`18rem`. Widths 390/768/1280. | **TO ADD**. |
| PG-3 | Errors are actionable human sentences: "What happened. What to do next." No raw codes (`browser_stopped`), wire keys, or JSON. | Rendered error text regex: no `[a-z_]+_[a-z_]+` code tokens, no `{`/`}` JSON, no `/tmp/` or `C:\` path; assert one `href` or `button` retry/next-step control inside the error region. Widths 390/1280. | **TO ADD**. |
| PG-4 | Destructive actions **confirm + undo where possible**: in-product confirmation naming the object and consequence; no `window.confirm`; no bare checkbox standing in for a confirm. | Page-side monkeypatch: `window.confirm`/`window.alert` must not be called (fail on call). For each `[data-destructive]`/`#enroll-force`: activation must open a `[role=dialog][aria-modal=true]` with a confirm and a cancel/undo; assert no raw checkbox-only submit. Width 1280. | **TO ADD** (a11y step tests generic dialog fixture behaviour, not this contract). |
| PG-5 | Times are **local + relative**: "just now" (<5s), "8s ago", exact local time on hover; no raw `Z` ISO or `%Y-%m-%d %H:%M:%S` in product copy. | DOM scan of time elements (`.ledger-time`, `#events td`, update fields): no `T\d\d:\d\d:\d\dZ` / `\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}` literal; relative string present or `title` with absolute local time. Width 1280. | **TO ADD**. |
| PG-6 | Numbers carry **units and an explicit window/source**: "newest 200 calls, 50 shown", never a bare "200" or "2 action items" hardcoded. | For each count node (`.final-stat .value`, `.workspace-counts .chip`, action-item count): regex `\d+\s+(calls|items|lines|runs|sessions|…)`; assert count equals derived DOM item count, not a constant. Widths 390/1280. | **TO ADD**. |
| PG-7 | One current-page marker per document; one nav model per breakpoint; every destination resolves to visible content. | `document.querySelectorAll('[aria-current="page"],[aria-current="true"]').length === 1` (breadcrumb `location` exempt). Assert no duplicate `href` across nav surfaces; click every nav `href` and assert target `h1` visible. Widths 390/1280. | **PARTIAL — a11y** has a fixture-level closed-nav contract (`device-ui-a11y.test.mjs` nav tests) but no rendered `aria-current`/duplicate-nav assertion; finding F3 is unguarded. |

---

## 3. Component-level checklist

| ID | Standard (goal) | Automated assertion suggestion | Gate coverage |
|---|---|---|---|
| CO-1 | **Complete button states**: hover, pressed (`aria-pressed`), disabled, loading, success, failure — each visually and semantically distinct. | For each interactive control, cycle states with CDP and assert computed style differs between `:hover`, `[aria-pressed=true]`, `[disabled]`, `[aria-busy=true]`, and a success/failure status; assert `aria-live` text non-empty on load/success/failure. Width 1280. | **PARTIAL — a11y/accept** verify hover + focus + a generic live-region, but not all six states per control. |
| CO-2 | **Visible focus and order**: every interactive element shows a ≥2px solid ring at ≥3:1; Tab order is DOM order; no offscreen focus stops, no keyboard traps. | CDP Tab walk (24 presses): `(document.activeElement)` visible, ring style solid ≥2px, no `noVisibleFocus`, focus wraps; ring on all interactive roles at 200% zoom. Widths 390/1280. | **COVERED — accept** (real Tab + `checkFocus`, focus/reduced-motion/zoom at `device-ui-browser.mjs:636-784`); **PARTIAL — a11y** fixture-only. Keep rendered assertion. |
| CO-3 | **Touch targets ≥40px** on mobile (≥44px enhanced), ≥32px on desktop; hit-testing must resolve to the control, not an overlay. | For visible `a[href],button,[role=button],input:not([type=hidden]),select,textarea,summary,[role=tab],[role=link]`: assert `rect.width>=40 && rect.height>=40` at 390, `>=32` at 1280; `document.elementFromPoint(center)` is the control or descendant. Exclude only offscreen skip links. Do **not** exempt `.rail-btn`, `.seg-*`, `summary`, or checkbox inputs. Widths 320/390/768/…/2015. | **PARTIAL — a11y** asserts ≥32px on captured fixtures, not 40px on rendered pages, no hit-testing, and is fixture-only in CI; sweep records sub-40 at every width (findings F1/F2). **TO ADD** the rendered 40px rule. |
| CO-4 | **Table alignment/density**: numeric columns right/aligned, stable row height, no overflow or interleaved text; timestamps/copy formatted (PG-5). | For each `table`: assert all cells in a numeric column share text-align and right-edge within 2px; row heights vary ≤4px; `scrollWidth-clientWidth<=1`; no vertical-text/overlap codes. Widths 390/768/1280/2015. | **TO ADD**. |
| CO-5 | **Drawer/dialog focus trap + Escape**: `role=dialog`, `aria-modal=true`, focus moved inside, Tab cycles inside (`outside=0`), `body.overflow:hidden`, Escape closes and restores focus; `<details>` mobile menus are either one complete nav surface or a real modal sheet. | CDP: open each dialog/drawer, 14 Tabs all inside, check `body.style.overflow`, press Escape, assert focus returns to trigger; assert a single nav surface per breakpoint. Widths 390/1280. | **PARTIAL — accept/a11y** verify generic dialogs and the console drawer (verified-good §2–3 of `ux-interaction-a11y.md`); the panel `<details>` menu Escape-returns-to-summary and duplicate-nav case (UX-deep P1) is unguarded. |

---

## 4. Layout thresholds

Sweep widths **320, 390, 768, 1024, 1280, 1440, 1920, 2015**; heights 844 and 1080
(`ux-responsive-matrix.md`). The current layout gate only receives static panel/landing
pages at 390/1280/1440 and height 900 — it never sees 320/1024/1920/2015, any live
`?view=` state, or the console.

| ID | Standard (goal) | Automated assertion suggestion | Gate coverage |
|---|---|---|---|
| LY-1 | No horizontal overflow at any width. | `documentElement.scrollWidth<=innerWidth+1` AND `body.scrollWidth<=body.clientWidth+1`, all 8 widths × both heights. | **PARTIAL — layout** checks document width at 390/1280/1440 only. **TO ADD** all widths/heights + console. (`ux-interaction-a11y.md` verified no overflow at 390/2015 by hand.) |
| LY-2 | No element paints outside the viewport; no nested horizontal scroll panes. | For every visible element (ancestor-aware, skip closed `DETAILS`/`position:fixed`): `right<=innerWidth+1 && left>=-1` unless ancestor has `overflow-x:auto|scroll|hidden|clip`; for `overflow-x∈{auto,scroll}` assert `scrollWidth-clientWidth<=1`, full item list in output. All widths. | **PARTIAL — layout** has the `edge()`/scroll-pane rule but caps reports at 4 items and only on static pages. **TO ADD** full list + live views. |
| LY-3 | No **one-character-per-line / vertical-letter** text collapse. | For text nodes ≥4 chars, visible, not in `pre/code/.xterm/[aria-hidden]`: `Range.selectNodeContents().getClientRects()`; fail when line count ≥`min(len,3)`, every rect width ≤`1.6×fontSize`, rects stack vertically and parent width ≤`2.6×fontSize`. All widths incl. 2015. | **TO ADD** (rule 4 of the matrix; no gate). Sweep recorded V at 768 (10 cells) and 1024 (2 cells). |
| LY-4 | No **overlapping** rendered text runs. | Leaf text elements ≥2 chars in viewport; clamp `Range` rects to element box; fail on non-ancestor pairs with `ix>3 && iy>3 && ix*iy>30px²`. All widths. | **TO ADD** (rule 5). |
| LY-5 | **Content-column utilisation** ≥0.55 and ≤1.02 of viewport; column never disappears. | `main|#content|[role=main]` width ÷ `innerWidth` in [0.55, 1.02]; assert a match exists. All widths. | **TO ADD** (rule 7; sweep recorded 0.82–1.00 on console Device tabs). |
| LY-6 | **Sticky headers never occlude headings/title**; `scroll-margin-top` ≥ stacked sticky height. | For each `h1`/target under a sticky row: after `scrollIntoView`, `rect.top >= stickyBottom` (no overlap); at phone breakpoint `scroll-margin-top >= 100px` when two 44px rows stack. Widths 390/768. | **TO ADD** (UX-deep P1 measured 13px occlusion). |
| LY-7 | Images/canvases not distorted. | `img`: scale ≤1.5 and aspect-ratio drift ≤0.12; `canvas`: `|attr-css|<=2` in both axes. All widths. | **TO ADD** (rule 8). |

---

## 5. Copy rules

### Terminology table (canonical term — use this everywhere in prose)

| Concept | Canonical | Do not use in prose |
|---|---|---|
| machine | **machine** | device, host, "this machine" as a second noun |
| session | **session** (`Session` as label) | work/terminal/operator session in prose |
| run | **run** | command, execution |
| call | **call** | operation, step, event, line, record, audit line |
| txn | **transaction** in UI (`txn` wire only) | raw `txn` in user copy |
| artifact/evidence | **evidence** in UI, **record** in ledger | artifact, "Viewport · frame" |
| feed state | **Feed: Live / Paused / Replay** | "Live view", "Following live"/"Follow live", "Stream mode" |
| console relationship | **Console link active / missing** | Linked/Not linked, enrolled (reserve for fleet) |
| update status | **Phase / Last check / Last result** | Verdict, Last outcome, Outcome |
| browser runtime | **browser runtime** | managed Chrome pack, browser pack in prose |
| attribution | **attribution** (operator/client/not recorded) | owner, author, caller, "no author retained" |
| enroll | **enroll** (US; ZH 注册) | Enrol, Enrolment, registration |

### Tone, capitalisation, punctuation

1. Sentence case for headings and buttons; no trailing period on chips or short
   statuses; a period on complete sentences; `…` (U+2026) only while work is in progress.
2. Errors read "What happened. What to do next." — one concrete next step; no lowercase
   fragments, raw codes, wire keys, paths or JSON.
3. Absence vocabulary is fixed: **never** (time), **not recorded** (facts), **none**
   (counts), **unverified** (signatures only).
4. Dangerous actions name their object ("End work session", "Stop browser", "Close
   terminal") and confirm the consequence; avoid "kill".
5. Numbers: unit + explicit window/source ("newest 200 calls, 50 shown"); relative time
   "just now"/"8s ago" with absolute local time on hover.
6. One labelled destination per surface; one noun per concept; US `enroll` in every
   surface, ZH `注册` consistently.

Automated assertions: CP-1 terminology scan — fail on any banned variant from the table
in rendered text (selector `body`, regex per row, widths 390/1280) — **TO ADD**;
CP-2 punctuation/tone — fail on lowercase error fragments, trailing period on chips,
raw `Z` timestamps, `/tmp/` or `C:\` paths (regex over all text nodes) — **TO ADD**.

---

## 6. Assertion / gate-coverage summary

This consolidates §2–§5. "Covered" means an existing committed gate already fails on
the violation; every **TO ADD** row is a proposed assertion, not a shipped one.

| Standards | Assertion (selector / threshold / width) | Status |
|---|---|---|
| PG-1, PR-2/7 | status strip present with machine + feed + action; FCP ≤3s; exactly one `h1`; widths 390/1280 | `h1` count **COVERED — layout**; content/timing **TO ADD** |
| PG-2 | one sentence + one action per empty-state container; measure ≥`18rem`; 390/768/1280 | **TO ADD** |
| PG-3 | no code/JSON/path regex in text; one retry control per error; 390/1280 | **TO ADD** |
| PG-4 | `window.confirm` not called; `[role=dialog]` confirm for `[data-destructive]`; 1280 | **TO ADD** |
| PG-5 | no raw ISO/`Z` or `%Y-%m-%d %H:%M:%S`; relative or hover-title; 1280 | **TO ADD** |
| PG-6 | counts carry unit + derived not hardcoded; 390/1280 | **TO ADD** |
| PG-7 | exactly one `aria-current=page/true`; no duplicate nav `href`; 390/1280 | **PARTIAL — a11y fixture nav tests only** |
| CO-1 | six button states distinct + live announcement; 1280 | **PARTIAL — a11y/accept** (hover/focus/live only) |
| CO-2 | Tab ring solid ≥2px ≥3:1, no offscreen/traps, at 200%; 390/1280 | **COVERED — accept** (fixture-partial in a11y) |
| CO-3 | `min(w,h)>=40` at 390, `>=32` at 1280, hit-tested, no exemptions; all 8 widths | **PARTIAL — a11y** (32px fixtures, no hit-test) |
| CO-4 | table column alignment/density, no overflow/overlap; 390/768/1280/2015 | **TO ADD** |
| CO-5 | dialog/drawer focus trap + Escape + focus restore; 390/1280 | **PARTIAL — accept/a11y** (generic only; panel `<details>` unguarded) |
| LY-1 | `scrollWidth<=innerWidth+1`, all 8 widths × 844/1080 | **PARTIAL — layout** (390/1280/1440 static only) |
| LY-2 | right-edge ≤viewport + `scrollWidth-clientWidth<=1`, full list | **PARTIAL — layout** (cap 4, static only) |
| LY-3 | one-char-per-line V rule (§4); all widths incl. 2015 | **TO ADD** |
| LY-4 | text-overlap `ix*iy>30px²`; all widths | **TO ADD** |
| LY-5 | main-column ratio ∈[0.55,1.02]; all widths | **TO ADD** |
| LY-6 | sticky bottom ≤ heading top after scroll; scroll-margin ≥100px at phone | **TO ADD** |
| LY-7 | image scale ≤1.5, aspect drift ≤0.12, canvas attr≈css; all widths | **TO ADD** |
| CP-1/2 | terminology/punctuation regex scan; 390/1280 | **TO ADD** |

**Net:** of 21 assertions, `h1` count and focus/Tab are covered; document width,
scroll panes, hit areas, `aria-current`/nav, button states, dialogs and page inventory
are **partial**; one-char text, overlap, column utilisation, sticky occlusion, image
scaling, empty/error/time/count/copy rules and destructive/dialog contracts are
**to add**. The a11y CI step validates checker behaviour on *fixtures*, not the
rendered panel (`a11y-coverage-audit.md`); wiring the rendered pair into CI is the
highest-priority gate work.

---

## 7. Goals vs current — explicit counterexample list

These are **current known defects**, listed as counterexamples. Every one is a
**GOAL (standard above) vs CURRENT (observed defect)** — none is claimed fixed.
Re-check against a fresh audit before ever changing a status here.

| # | Defect (current, observed) | Goal it violates | Evidence |
|---|---|---|---|
| 1 | **Version/status contradiction**: Activity prints `stable · 0.1.0 · live` while Machine says `v0.1.0 · dev build`, `Channel stable`, `Binary sha256 unverified`. Unsigned dev binary borrows a release channel. | PR-1, PR-4 | `ux-audit-panel-deep.md` P0; `src/activity.rs:2521-2544`, `src/panel.rs:1095-1107,1482-1484,1713-1722` |
| 2 | **Inert Live/Paused/Replay**: segmented buttons have no JS handler; clicking Paused leaves `aria-pressed` Live:true, no announcement. | PR-3, PR-4, CO-1, PG-7 | `ux-audit-panel-deep.md` P1; `ux-interaction-a11y.md` F4; `src/panel.rs:742-744,1283-1287` |
| 3 | **Duplicate/incomplete nav + keyboard trap-ish `<details>`**: at 390 the hamburger menu holds Ops+Activity while the tabbar holds Ops+Activity+Terminal+Machine; 32px links; Escape leaves `<details open>` with focus on `<summary>`. | PR-5, PR-6, CO-3, CO-5, PG-7 | `ux-audit-panel-deep.md` P1; `src/panel.rs:1165-1187,1216-1225` |
| 4 | **Raw JSON / temp-path copy in UI**: "Copy diagnostics"/"Recent events" dump `/tmp/…`, `startedAt` ISO UTC, `cat "/tmp/…/token"`; browser shows `Browser unavailable: browser_stopped`. | PR-8, PG-3, PG-5, CP-2 | `ux-audit-panel-deep.md` P2; `src/panel.rs:2041`, `src/activity.rs:1906,2702`, `panel-workspace.js:944-951` |
| 5 | **13px checkbox / sub-40px targets**: `#enroll-force`, `#enroll-plaintext` are 13×13; `Enroll this machine` 155×32, `Check now` 100×32, `Open Live view` 128×32; console `⋯` 32×40, `All` 35×40. | PR-6, CO-3 | `ux-audit-panel-deep.md` P2; `ux-interaction-a11y.md` F1/F2; `ux-responsive-matrix.md` T counts at every width |
| 6 | **`Enrol`/`Enroll`** (and `Following live`/`Follow live`, `loopback only`/`this machine only`): one action, three spellings. | PR-5, CP-1 | `ux-copy-audit.md` conflict 1, 3–5; `src/panel.rs:1808,1309,1842` |
| 7 | **"Running" repeated 5×** (sidebar, strip, stat, footer, machine Process) plus 2–3× brand; scope said three ways; hardcoded `2 action items`. | PR-1, PR-5, PG-6 | `ux-audit-panel-deep.md` P2; `src/panel.rs:1171-1172,1223,1277-1279,1282,1292,1479` |
| 8 | **`window.confirm`** for destructive actions ("Stop the browser? All browser tabs will close."); token rotation is a bare checkbox with no confirm/undo. | PR-3, PR-4, PG-4, CO-5 | `ux-audit-panel-deep.md` P2; `panel-workspace.js:944-951`, `src/panel.rs:1713-1722,1759-1778` |
| 9 | **Hardcoded "2 action items"** — fixed literal instead of derived count; contradictory counts (Ops `Calls 1 recorded` vs Timeline `0 calls`). | PR-1, PG-6 | `ux-audit-panel-deep.md` P1/P2; `src/panel.rs:1282,1296`, `src/panel_workspace.rs:710-714` |
| 10 | **Vertical-letter / one-character-per-line collapse** across the 320–2015 sweep: `Summrise`, `Activity`, `Workspace`, `Timeline`, `Terminal`, `Machine` collapse to 1px-wide vertical stacks (V at 768 ×10 and 1024 ×2); the layout gate never runs 320/1024/1920/2015, so the 2015 end of the range is unguarded. | PR-8, LY-3, LY-1 | `ux-responsive-matrix.md` V cells + rule 4 + "What the current gate misses"; `ux-audit-panel-deep.md` walk at 2015 |

Additional not-yet-fixed items referenced by the audits (same goals-vs-current rule
applies): broken `/panel#terminal` destination and "View activity" → Ops
(`ux-audit-panel-deep.md` P0/P1); sticky header occluding `h1` by 13px at 390
(P1, LY-6); 99px orphaned empty-state paragraph (P1, PG-2); `aria-current` ×2–3
(`ux-interaction-a11y.md` F3); disabled button with `cursor:pointer` (F5).

---

*This is a goals document. Do not read any standard here as a claim of current
implementation. Gate coverage reflects the committed gates at the time of writing;
re-verify against CI before changing a status.*
