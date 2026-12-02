# Panel keyboard reachability — product ruling

Date: 2026-11-30
Worktree: `/home/zss/summrise-product/.superpowers/worktrees/device-panel-ai-workspace` (branch `feat/device-panel-ai-workspace`)
Commits: `8f5d0687` (product + tests), `ebee732f` (this record), follow-ups `cfc9e19b` (the
description follows the visible note), `6338d217` (content-height re-measurement) and `35c91e10`
(region attributes written only on change), base `58e94f82` (verified `git rev-parse HEAD` before
the first edit)

> **Review-round-1 correction.** The first version of "How this was found" claimed that nothing in
> the region was focusable, that no alternative keyboard path existed, and that no fixture
> overflows at 1280. All three are false: every event row's native `Evidence` summary was already
> focusable, and the bounded fixtures already existed and clip at 1280. The section below is the
> verified account; the describedby and measurement rules were also tightened by the follow-up
> commits above.

## How this was found

Above 900px the AI activity event list is a bounded scroll region: `#workspace-event-list` inside
`.workspace-event-scroll`, styled `max-height:36rem; overflow:auto`
(`device/device/src/panel_workspace.rs`). Every event row renders a native
`<details><summary>Evidence</summary></details>` — SSR at
`device/device/src/panel_workspace.rs:~605`, live in `ensureEvidence`/`createEventRow` in
`device/device/assets/panel-workspace.js` — and every `<summary>` is focusable. Tab therefore did
reach the clipped rows, one row toggle at a time, and the browser scrolled the focused row into
view.

What the region did not have was a direct stop of its own: the scroll container itself was not
focusable, was not named as a region, and the visible bounds note was not associated with it. A
keyboard user could only walk the rows' toggles — there was no PageDown/End/Home scrolling of the
region as a whole — and an assistive-technology user was not told what the region is or that its
window is audit-bounded. Clipped rows were never hidden from the accessibility tree, so the AT gap
was the missing name and description, not lost content. That missing direct, named, described scroll
stop is the defect; it is not that the clipped rows were unreachable. At ≤900px the same stylesheet drops the
max-height, so the list is unbounded and shows every row.

No gate covered the clipped state: the existing keyboard gates Tab through the page at 390px only,
and at that width the list never clips. Nothing keyboard-tested the region at 1280, the width where
it actually scrolls. The bounded state was already in the matrix: `panel-bounded-long` and
`panel-workspace-bounded-long` existed at the base (`58e94f82`; `DEVICE_UI_CASES` in `device/device/src/http.rs` and `REQUIRED_CASES` in
`device/device/src/http.rs` and `scripts/device-ui-browser.mjs`) and render an audit-truncated page
whose event list clips at 1280/1440 while the 390 layout is unbounded. Their pre-fix 1280 semantic
artifacts list 50 and 3 focusable `Evidence` summaries respectively
(`/tmp/device-panel-semantic-v6/device-ui-xHZsPe/`); after the fix the same fixtures' 1280/1440
artifacts mark the list itself focusable while the 390 artifact does not, which is the measured
rule exercising the fixture's clipped state.

The defect is real in the product, not a test artefact: at the widths where the region clips, the
region itself had no direct, named, described scroll stop. The fix is product-only (markup + live
measurement); the existing keyboard interaction could not cover the clipped state because it only
ever exercised 390px, so one real-Chrome keyboard interaction was added at 1280 (additive; no
existing assertion was weakened).

## Ruling

**The clipped list is the keyboard scroll region, and it is focusable exactly while it clips.**

- **The scroll container is the list.** `ol#workspace-event-list` is what scrolls
  (`max-height:36rem; overflow:auto`), so the list itself takes `tabindex="0"`. Focusing its wrapper
  would not let arrow keys scroll it: the wrapper is not a scroll ancestor of the focused node.
- **Focusability is measured, never fixed.** `markBoundedList()` in
  `device/device/assets/panel-workspace.js` — the same measurement that drives the `data-scrollable`
  bottom fade — adds `tabindex="0"` only while
  `!list.hidden && list.scrollHeight - list.clientHeight > 1`, and removes the attribute otherwise.
  The honest rule is "a scroll region only while there is something to scroll":
  - a list that already shows every row (the gate's short two-event window) adds **no** Tab stop,
    so the fix does not introduce Tab-stop noise;
  - below the 900px breakpoint the media query sets `max-height:none`, the measurement sees no
    clip, and the narrow layout — already fully reachable — never gains a stop;
  - resizing across the breakpoint re-measures: the stop appears with clipping and disappears when
    the rows fit again;
  - a hidden list (empty/unreadable state) is never focusable.
  The measurement re-runs on the existing `resize` listener, on the capture-phase `scroll` listener,
  after every poll reconciliation (including once more after the render creates or hides the bounds
  note), and whenever the content height changes without those events: a capture-phase `toggle`
  listener re-measures when a row's `Evidence` details opens or closes, and — where the platform
  provides it — a `ResizeObserver` on the list covers the same change, so the Tab stop and fade
  cannot stay stale while a poll is disconnected. The attribute writes themselves happen only on
  transitions, so repeated scroll frames do not rewrite identical `tabindex`/`aria-describedby`
  values. SSR first paint and live replacement converge on the same state.
- **The region has a readable name.** SSR always renders
  `aria-label="AI activity events"` on the list: it names the list at every width, and when the list
  is a focusable region the name says what it is (the parent section keeps its own `AI activity`
  region label).
- **The bounds note explains the clip.** The note after the list
  (`Showing the newest 50 calls in this view.` from the live layer, or
  `The newest 200 lines; older lines are not shown.` from an audit-truncated SSR page) stays a
  normal visible paragraph: it is still readable in browse mode and on screen. While the audit
  window is bounded, SSR renders `aria-describedby="workspace-bounded"` on the list and the live
  layer applies the same rule: the description is set whenever the bounds note is visible — whether
  or not this viewport happens to fit the rows — and removed when an unbounded window has no note.
  The description follows the note, not the measured clip, so a truncated-but-fitting list keeps
  the association it was painted with instead of losing it on the first measurement; tabbing to the
  region announces the explanation, not just the name. The server never
  renders `tabindex`: it cannot know the viewport, and a server Tab stop would be dead at ≤900px
  where the list never clips.
- **The ring is the page's ring.** The list inherits the panel's universal
  `:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }`; the workspace sheet
  deliberately does not override it. Measured focus contrast on the panel surface is **5.236:1**
  (the focus audit requires ≥3:1; the outline is 2px solid with a 2px offset, which the focus audit
  requires).
- **No layout shift.** `tabindex` and ARIA attributes do not participate in layout, and the outline
  paints outside the box without taking space. The 60-case visual matrix — which measures document
  overflow, pane overflow, clipping and every control/text metric at 390/1280/1440 — stayed green,
  and the focused full-page screenshot shows the same layout with only the ring added.

## Cost if wrong

If the rule is too aggressive (always focusable), every short list becomes a Tab stop that does
nothing, and a screen-reader user meets an empty list as if it were a control — the regression the
"measured, not fixed" rule exists to prevent. If it is too loose (not focusable when clipped), the
region has no direct scroll stop again: the rows are only reachable by walking every Evidence
toggle, no key pages the region, and AT is not told it scrolls or continues. If the region is
focusable but unnamed or undescribed, a keyboard/AT user lands on a region that does not say what it
is or why it is clipped. The measurement is taken from the same geometry the fade uses, so the Tab
stop and the visual "more below" cue cannot disagree.

## Evidence

| Gate | Result |
| --- | --- |
| `cargo fmt --manifest-path device/Cargo.toml --all -- --check` | exit 0 |
| `cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings` | exit 0 |
| `cargo test --manifest-path device/Cargo.toml -p summrise-device` | 989 passed, 0 failed, 2 ignored (the real-browser gate is one of the ignored tests) |
| `node --test scripts/*.test.mjs` | 224 pass, 0 fail (the follow-up wave adds 5 workspace tests: description for a visible note even when every row fits, a truncated-but-fitting poll keeps the description, content-height re-measurement, the Evidence-toggle re-measure fallback, and transition-only attribute writes; round 1 added the measured Tab-stop rule and same-render description) |
| `SUMMRISE_DEVICE_UI_OUT=/tmp/keyboard-round2 ... device_ui_browser_acceptance -- --ignored --nocapture` | `{"status":"pass","cases":60,"interactions":33,"evidence":"/tmp/keyboard-round2/device-ui-CSA06X"}` — 60/60 cases, 33/33 interactions (32 baseline + the added `panel-workspace-keyboard-scroll`), zero case/interaction failures; the fixture semantic artifacts mark the list focusable at 1280/1440 (`panel-bounded-long`, `panel-workspace-bounded-long`) and not at 390 |

The added real-Chrome interaction `panel-workspace-keyboard-scroll` drives the production live layer
through both measurement states on the real panel page at 1280: a 2-event poll first (asserts no
`tabindex` and no bounds note), then a bounded 40-event poll that clips (asserts `tabindex="0"`, the
`AI activity events` name, `aria-describedby="workspace-bounded"`, a visible note whose text starts
`Showing the newest`, and real vertical overflow). It then presses **Tab** until the region is
focused (asserting focus and `:focus-visible`), runs the focus accessibility audit at 1280 (green,
`focusContrast` 5.236), captures
`panel-workspace-keyboard-scroll-focus-1280.png`, and asserts the keyboard scroll contract:

- **PageDown** moves `scrollTop` off the top;
- **End** reaches the bottom and the oldest row's box is inside the list's box (the clipped row is
  actually reachable);
- **ArrowUp** moves the region back up;
- **Home** returns `scrollTop` to 0;
- **390px** resize makes the list unbounded and removes the Tab stop again; resizing back to 1280
  restores it — the honest rule follows layout.

The interaction reports
`{namedRegion, describedByNote, tabReached, focusContrast: 5.236, paged, oldestRowReachable,
arrowKeysScroll, homeRestored, narrowUnclippedHasNoStop, resizeRestoresStop}` all true.

## Notes

- `scripts/device-ui-a11y.mjs` and `scripts/device-ui-semantic.mjs` are unchanged: the added node
  carries native `list` semantics (no role override), its name comes from `aria-label`, and the
  semantic-acceptance presets require/forbid no list fact, so all 60 visual cases (each including its
  semantic tree artifact) stayed green without widening a preset.
- The bounds note keeps its existing wording and its place after the list; the additions are the
  `aria-describedby` wiring that makes it the region's announced explanation (following the visible
  note in both layers), the measured Tab stop, and the measurement re-runs that keep both honest as
  the viewport, the poll, or a row's evidence state changes.
- The `panel-workspace-keyboard-scroll` interaction is the only driver change: one new
  `record(...)` and the two parameters (`runDir`, `helper`) it needs on the existing
  `workspaceInteractions` call. No existing assertion was weakened or removed.
