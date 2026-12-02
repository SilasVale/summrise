# Review record — Device Panel Visual Hierarchy

Date: 2026-11-30
Worktree: `/home/zss/summrise-product/.superpowers/worktrees/device-panel-ai-workspace`
Branch: `feat/device-panel-ai-workspace`, base `6abadb00002ef425ba1c8e1b0405129ed3b59b53`
Revision: second pass after the independent review of `6e941dc3` (fixes and corrections below).
Scope: the device panel workspace (`/panel`) as rendered by the Rust SSR page and its live layer,
judged only from the real-Chrome capture — no mock-ups, no guesses.

## Evidence

- **Before** (captured at `6abadb00`, 60 cases / 32 interactions, `status pass`):
  `/tmp/device-panel-semantic-v8/device-ui-qQu16A/`
- **After** (this revision, 60/60 cases, 32/32 interactions, `status pass`):
  `/tmp/device-panel-visual-after2/device-ui-8wmkUA/`
- Gate command (real Chrome, unchanged script and thresholds):
  `SUMMRISE_DEVICE_UI_OUT=/tmp/device-panel-visual-after2 PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance`
- Contract files untouched: `scripts/device-ui-semantic.mjs`, `scripts/device-ui-browser.mjs`, and
  their tests are not modified by this change. The scroll-end assertion below therefore lives in the
  product JS's Node test (`scripts/panel-workspace.test.mjs`) plus a recorded real-Chrome probe, not
  in the frozen acceptance script.

The product model is unchanged: AI activity on the left, Live view on the right, Follow current,
collapsed Machine details, and the honest Working/Done/Failed/Refused/Unknown vocabulary.

## Findings

| # | Finding (phenomenon) | Before → after screenshot | Category | Verdict |
| --- | --- | --- | --- | --- |
| 1 | Collapsed summary rendered as one run-together string: "Machine detailsConnection · Build · Updates · Diagnostics". | `panel-normal-1280.png`, `panel-normal-390.png` → same files in after dir | hierarchy / spacing | **Fixed** (revised: inline hint margin; the first pass's inline-flex row was replaced) |
| 2 | Bounded event list clipped the newest row mid-height at the card edge; the list scrolled but Chrome's overlay scrollbar drew nothing at rest, so there was no cue that more activity existed. | `panel-workspace-bounded-long-1280.png` → same file in after dir | empty-state / affordance | **Fixed** |
| 3 | The empty Terminal canvas was a fixed 20rem blank box with one centred sentence; at 1280 it dominated the Live view and at 390 it pushed AI activity below the fold. | `panel-workspace-machine-1280.png`, `panel-normal-390.png` → same files in after dir | hierarchy / empty states | **Fixed** (canvas only; stacking order rejected — see below) |
| 4 | The disabled "Files — available in a later stage" tab was drawn as a filled peer tab; at 390px it wrapped alone onto a second row and the tablist read as three tabs where one was broken. | `panel-normal-390.png` → same file in after dir | spacing / contrast | **Fixed** |
| 5 | Browser actions Navigate / Close tab / Stop browser were three identical equal-width buttons, so the row had no primary action and read as three peers. | `panel-workspace-browser-1280.png` → same file in after dir | hierarchy / link-vs-button | **Fixed** |
| 6 | The AI activity pane head carried a bare count badge ("1", "3", "0") that duplicated the counts row below it and read like an unread count. | `panel-normal-1280.png` → same file in after dir | repeated information | **Fixed** (badge only; the counts row was not removed by this fix — see finding 9) |
| 7 | "Machine details" exists twice: a hero anchor styled as a button (jumps to the disclosure) and the collapsed disclosure itself. Same label, different behaviour. | `panel-normal-1280.png` → same file in after dir | repeated information / link-vs-button | **Rejected** (see below) |
| 8 | Adversarial audit tokens (very long URL, path, command) break at arbitrary characters into a wall of fragments; e.g. `https://example.test/wor` / `kspace`. | `panel-workspace-bounded-long-1280.png` → same file in after dir | truncation | **Rejected** (see below) |
| 9 | An unreadable audit still printed a confident "0 calls / 0 failures / 0 refused" above "The device's audit could not be read." — unknown displayed as zero. | `panel-unreadable-1280.png` → same file in after dir | empty states / truthfulness | **Fixed** (revised: row suppressed) |

Selection-vs-weight: in the AI activity session bar the selected session's label reads lighter than
the adjacent "Machine work" option. This is pre-existing (present in the before capture), is not part
of the required-hierarchy defects, and is left unchanged — recorded here so it is not mistaken for a
regression.

## Fixes

### 1. Collapsed Machine details summary — inline gap, marker stays on line 1

Root cause: `panel.rs` rendered `<summary><span>Machine details</span><span class="hint">…</span></summary>`
with no display rule; two inline spans concatenate. The first pass made the pair an inline-flex row;
that was **wrong at 390px**: the flex box takes the full line width, so the native marker no longer
fits beside it and was orphaned on a line of its own — the collapsed summary rendered as three lines
("▶" / "Machine details" / "Connection · Build · Updates · Diagnostics"), grew 70→95px, and the 390
page only shrank 136px instead of 160px.

The final fix keeps the summary content inline: the label and the `span.hint` are direct inline
children of the summary, and the only separation is `.machine-details > summary > .hint {
margin-left: var(--sp-3) }`. There is no block/flex/grid wrapper that could be full-width, so the
native marker always shares the first line with the label; the summary itself stays `list-item`, so
it is still a native disclosure. At 390 the summary is two lines — "▶ Machine details  Connection ·
Build ·" then "Updates · Diagnostics" — and page height is 2130px (was 2290px in the before
capture: the expected 160px reduction).

Proof: after `panel-normal-390.png` shows the marker beside the label; Rust
`the_collapsed_machine_details_keep_the_label_apart_from_its_sections` asserts the summary has
exactly two inline `<span>` children (label then hint), no `machine-details-summary` wrapper, no
flex/grid display on the summary, and the hint's inline `margin-left`.

### 2. Bounded event list — keep the scroll region, add a measured affordance

Root cause: `.workspace-event-list` was `max-height:36rem; overflow:auto`. It was scrollable, but the
newest row was cut mid-height at the card edge and Chrome's overlay scrollbars draw nothing at rest,
so the cut looked like a rendering break rather than "more below". The list remains a bounded scroll
region (no height growth). A wrapper, `.workspace-event-scroll`, carries a bottom fade overlay
(`::after`, `pointer-events:none`) that the live layer switches on only while it measures more rows
below (`data-scrollable`, measured on poll, resize and scroll, cleared at the end of the list).

The demonstrated cue in the CDP evidence is the fade: CDP screenshots hide overlay scrollbars, so
the thin painted scrollbar is for live pointer users only and is deliberately not claimed as visible
in the evidence PNGs. One earlier iteration (a pure-CSS scroll shadow painted as `background` on the
list) failed the acceptance's contrast contract (`text-contrast-unmeasured`: a text ancestor with
unsupported paint), so the affordance lives on an inert sibling overlay; a Rust test forbids
`background` paint on the list rule.

The fade listener is capture-phase on the activity section (`activity.addEventListener("scroll",
markBoundedList, true)`), not bound to the list that existed at startup: the first poll can create
the list after load (empty/unreadable pages start without one), and a listener bound to the initial
list would leave later lists unmeasured. Coverage: `scripts/panel-workspace.test.mjs` now measures a
list with and without overflow, checks the fade clears when the scroll position reaches the end
(true→false), checks a hidden list never shows it, and asserts the capture-phase binding is present
instead of the stale direct binding. A one-off real-Chrome probe against the real SSR page (list
created by the first poll, 30 rows, 1280×900) returned
`{"rows":30,"createdByPoll":true,"overflowing":true,"scrollable":"true","scrollableAtEnd":"false","atEnd":true}`
— i.e. scrolling the real list to the end clears `data-scrollable` within the same 200ms observation.

### 3. Empty Terminal canvas

`.term-host` keeps its 20rem canvas for an attached terminal; while the host is `:empty` it is a
10rem placeholder with the same "No session attached" sentence. On the 390 capture this moved the AI
activity pane's top from 1243px to 1083px — **160px**, matching the canvas reduction (the earlier
record's "roughly 300px" was wrong). The 10rem↔20rem transition is an intentional layout shift: the
placeholder is compact, and the full canvas appears the moment a terminal attaches (the host stops
matching `:empty`). Narrow-screen stacking (`.workspace-live { order:-1 }`) was deliberately **not**
changed: it is a product decision to put the interactive pane first on narrow screens, and the
screenshot defect was the empty canvas's dominance, which is fixed.

### 4. Live resource tabs

`disabled` tabs are now transparent with a dashed border (unavailable, not a filled peer). At
`max-width: 600px` the tablist is a two-column grid: Terminal and Browser share the first row and
the unavailable Files tab spans the second row, replacing the ragged single-item wrap.

### 5. Browser action row

`#browser-navigate` now uses the panel's measured primary pair (`--accent-solid`/`--accent-fg`);
Close tab and Stop browser stay neutral. One primary per action row, and the row reads in the order
it acts.

### 6. AI activity count badge — corrected scope

The bare count chip in the pane head was removed. This fix removes the badge only; it does **not**
remove the counts row, and the first revision's claim that finding 6 also removed the unreadable
"0" was wrong. The counts row is handled by finding 9.

### 9. Unreadable audit must not print counts as zero

An unreadable audit has no counts to report; printing "0 calls / 0 failures / 0 refused" beside "The
device's audit could not be read." is unknown displayed as zero. The SSR now omits
`p.workspace-counts` when `view.audit_unreadable`, and `renderWorkspace` hides an existing counts row
on an unreadable snapshot (`counts.hidden = view.audit_unreadable === true`) and keeps updating it
otherwise. Rust
`the_workspace_says_when_it_is_empty_bounded_or_unreadable` now asserts the unreadable page contains
no `workspace-counts` row and no "0 failures", while a readable audit still renders its counts row.

## Rejections (kept as-is, with reason)

### 7. Two "Machine details" entry points

The hero's secondary action is a same-page shortcut for a long page; the summary at the bottom is the
collapsed disclosure the product model requires. Both are deliberate doors, and the hero label is
covered by the existing navigation tests. Making the shortcut auto-open the disclosure would be a
behaviour change (new live-layer coupling) outside this visual pass; the legibility defect that made
the pair look accidental is fixed by finding 1. Recorded as a follow-up candidate rather than a silent
change.

### 8. Long unbreakable audit tokens

The event summaries are the audit's natural language; `https://example.test/very-long-url-…`,
`/tmp/directory…/notes.txt` and `command…` are adversarial-but-honest fixture values. Truncating or
clamping would hide the evidence the panel exists to show, and CSS cannot introduce better break
opportunities inside a path-like token without rewriting audit-derived text. The fixture exists to
prove the panel does not invent or drop text, so the ragged wrap is accepted.

## Verification

| Gate | Result |
| --- | --- |
| `cargo fmt --manifest-path device/Cargo.toml --all -- --check` | exit 0 |
| `cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings` | exit 0 |
| `cargo test --manifest-path device/Cargo.toml -p summrise-device` | 987 passed, 0 failed, 2 ignored (bin) + all integration targets green |
| `node --test scripts/*.test.mjs` | 200 passed, 0 failed |
| Real Chrome acceptance (fresh output dir) | `driver.exit=0`; **status pass**, 60/60 cases, 32/32 interactions, evidence `/tmp/device-panel-visual-after2/device-ui-8wmkUA` |
| Real-Chrome bounded-list scroll probe (one-off, real SSR + real product JS/CSS) | 30 rows created by the first poll, fade on while overflowing, `data-scrollable="false"` after scrolling to the end |

Run note: an earlier acceptance run during the first pass failed only the real-browser interaction
`panel-workspace-browser` (`rapid Stop→Open did not list the real marker target`); the identical tree
re-ran 32/32, so that was a live-browser timing flake, not a regression. No gate threshold or gate
script was changed to reach any passing run.

## Independent review outcome

Reviewer: independent subagent, two rounds.

- Round 1 on `6e941dc3`: **Needs fixes** — Medium: the finding-1 fix orphaned the native
  disclosure marker at 390 (marker on its own line); Low: the audit-unreadable state still printed
  a confident "0 calls 0 failures 0 refused"; Low: the bounded-list fade had a stale listener path
  for lists created after load and no coverage. Findings 2–5 and gate integrity verified sound; the
  suspected "unselected tab looks heavier than selected" was disproved with measured pixels (both
  borders 1px, accent border is the higher-contrast one; the unselected label is darker, which is a
  pre-existing property of the shared rules, not a regression).
- Round 2 on `ae324577`: **Approved** — all three findings genuinely fixed (verified from the after2
  screenshots, markup/CSS, JS and tests). One residual Low: a page loaded while the audit is
  unreadable never re-creates the counts row client-side if a later poll becomes readable; filed as a
  follow-up rather than blocking.

Final gates at `ae324577`: fmt/clippy clean, 987 Rust tests, 200 Node tests, real Chrome `status pass`
60/60 cases and 32/32 interactions (`/tmp/device-panel-visual-after2/device-ui-8wmkUA`).

Observation for a later pass: keyboard-only users still cannot reach clipped older rows in the
bounded activity list (it is a pointer scroll region with no focus target and no alternative). That
is pre-existing, not introduced here.
