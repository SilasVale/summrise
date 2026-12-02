# Review record — Device Activity Visual Hierarchy

Date: 2026-11-30
Worktree: `/home/zss/summrise-product/.superpowers/worktrees/device-panel-ai-workspace`
Branch: `feat/device-panel-ai-workspace`, base `f4c6ca13b2870a1091b4adbe5c371d9cb1867304`
Revision: second pass after the independent review of `a203b6e3` (the product fixes were approved),
plus the fix for the review's round-2 Medium. This revision corrects four inaccurate record claims,
closes three evidence gaps — the missing session state and the destructive action are now covered by
real captures and a real interaction instead of by prose — and corrects the first attempt at the
no-session `h1` scale, which was a CSS no-op: a selector list does not pool specificity, so a
`.goal-missing` member stayed (0,1,0) and still lost `font-size` to the shared `.local-workspace h1`.
Its tree is `c4d54cca` (the separate test-side keyboard-scroll fix) plus `733a553e`, `0746cfcb`, the
first docs commit, and the CSS-scoping commit.
Scope: the device Activity document (`/activity`) as rendered by the Rust SSR page and its live
layer, judged only from the real-Chrome capture — no mock-ups, no guesses. This is the pass that
follows `2026-11-30-device-panel-visual-hierarchy.md`; the panel workspace is not changed here.

## Evidence

- **Before** (base `f4c6ca13`; 20 fixtures → 60/60 cases, 33/33 interactions, `status pass`):
  `/tmp/round11-final/device-ui-kOCJWL/`
- **After** (this revision's final tree, including the CSS-scoping fix; 21 fixtures →
  **63/63 cases, 34/34 interactions**, `status pass`): `/tmp/activity-css/device-ui-lkO9u1/`
  (the pre-fix gate run `/tmp/activity-gaps/device-ui-Uvj3Zt/` has the same counts; the 33 Activity
  fixture captures and the 11 `*-menu-open` captures are byte-identical between the two runs, so the
  fix changed the cascade and not the pixels. The live interaction screenshots
  (`activity-run-detail`, `mobile-navigation-activity`, `live-pty`, …) are not part of that claim —
  they capture live data and differ run to run for reasons unrelated to this change.)
- Gate command (real Chrome; the driver captures every fixture at 390, 1280 and 1440, so the one
  new fixture is three new cases and the one new Activity interaction is one new interaction):
  `SUMMRISE_DEVICE_UI_OUT=/tmp/activity-css PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device -- --ignored device_ui_browser_acceptance`
- "No existing assertion changed" refers to the gate script; two Rust renderer-test assertions were
  necessarily retargeted to the scoped selectors (net stricter).
- Product changes in this revision: `device/device/src/activity.rs` (the fixture-facing h1 scale
  rules) and `device/device/src/http.rs` (the fixture and its manifest contract test only). The
  Activity-only abort form helper in `device/device/src/panel.rs` came from `a203b6e3`, not from
  this revision. The gate script is extended **additively**: `scripts/device-ui-browser.mjs` gains
  one fixture-case registration, one new interaction, and a rendered `h1` scale check, and
  `scripts/device-ui-browser.test.mjs` gains the same fixture name in its manifest unit test. No
  existing case, expectation, threshold or assertion is changed or relaxed. The emitted matrix grew
  from 60 to 63 cases because every fixture is captured at three widths.

The product model is unchanged: one session's work, the goal as the title, receipts compared with
observed rows, the honest Working/Done/Failed/Refused/Unknown vocabulary. This pass only moved
counts to one scale per level, made zeros calm and failures loud, gave the destructive Owner action
a destructive affordance, and stopped unknown states from printing as absence.

## Findings

Screenshot names below are the same file in the before and after evidence directories.

| # | Finding (phenomenon) | Before → after screenshot | Category | Verdict |
| --- | --- | --- | --- | --- |
| 1 | The same counts were printed at three scales at once: hero (`1 transaction · 1 call · 0 refused · 0 files written`), the entry line (`59.0s · 1 call · 0 failures · 0 refused · receipt →`), and `Observed in this window: 1 call · 0 failures · 0 refused` — identical numbers with no stated scope difference. | `activity-working-1280.png` | repeated information / hierarchy | **Fixed** (see 1) |
| 2 | `0 failures so far · 0 refused` was painted in the error colour in the Left block; a clean working transaction's last line shouted a warning about zeroes. The orphan's `1 call in this window · 0 failures` was red for the same reason. | `activity-working-1280.png`, `activity-orphan-1280.png`; unit tests pin both branches | contrast / truthfulness | **Fixed** (see 2) |
| 3 | `Abort transaction` was an unstyled native button sitting directly under body text, immediately after the receipt paragraph; nothing on the control or its container said destructive, and there was no consequence link. | `activity-working-1280.png`, `activity-working-390.png`, `activity-forced-colors-390.png`; gate interaction `activity-abort-native-post-and-closed-record` | link-vs-button / affordance | **Fixed** (see 3) |
| 4 | `Current work · Session session-fixture-current · fixture author` was one run-on meta label with no level of its own, and it still said "Current work" for a committed or aborted transaction. The session id and holder were already in the goal meta and the Device sessions rail. | `activity-closed-failure-1280.png`, `activity-aborted-1280.png` | hierarchy / repeated information | **Fixed** (see 4) |
| 5 | In the unavailable-goal and no-goal states the page `h1` was rendered at 13px/500 body size — smaller than the 18px `h2`s it introduced — so the document's outline read as if the ledger title were the page title. The missing-session state belonged to the same family and had no fixture. | `activity-closed-failure-1280.png`, `activity-no-goal-1280.png`, `activity-missing-session-1280.png` (new) | hierarchy | **Fixed** (see 5) |
| 6 | The session totals line omitted failures. A session whose single transaction was committed over a failed call read `1 transaction · 1 call · 0 refused · 0 files written` at the top — all clear above the only failure in the record. | `activity-closed-failure-1280.png`; `the_goal_totals_are_the_sessions_own` now sums non-zero failures | truthfulness / hierarchy | **Fixed** (see 6) |
| 7 | The refusal callout contradicted the entry it annotated: `1 refused · 0 failures recorded for this work` beside `Observed in this window: 1 call · 1 failure · 1 refused` and a visible failed row — two count vocabularies printed as one sentence. | `activity-refused-1280.png`, `activity-refused-390.png` | truthfulness | **Fixed** (see 7) |
| 8 | An unreadable record printed `No session on this machine.` in the rail — an unknown printed as an absence — and its body was a bare title: the only explanation of the state (`The device's audit could not be read`) lived inside the collapsed All-activity disclosure. | `activity-unreadable-1280.png` | empty states / truthfulness | **Fixed** (see 8) |
| 9 | At 390px the ledger line wrapped in the wrong order: `14:22` stranded on its own line above the title, then the title, then the state chip alone between title and counts, then the counts. | `activity-working-390.png`, `activity-closed-failure-390.png` | spacing / hierarchy | **Fixed** (see 9) |
| 10 | Secondary-group headings concatenated with their notes: `No session recorded the audit kept the work, not its scope` (and, for the machine group, `Machine the console, the panel, the install door…`) — one run-on sentence where a heading and a note were intended. | `activity-orphan-1280.png` | hierarchy / typography | **Fixed** (see 10) |
| 11 | In `activity-multi-long` the adversarial goal/holder string is rendered at five levels (h1 goal, goal meta holder, entry purpose, Said quote, rail holder) and the 390 page is 5,444px tall (5,890px before). | `activity-multi-long-1280.png`, `activity-multi-long-390.png` | repeated information / truncation | **Rejected** (see 11) |
| 12 | Under forced colours the decorative dots (ledger spark, session dot, breadcrumb dot) disappear because they are background-only. | `activity-forced-colors-390.png` | contrast | **Rejected** (see 12) |
| 13 | In the before capture `activity-zoom-visual-200.png` is byte-identical to `activity-working-1280.png` (sha256 `42a24429…`), so the 200% artefact appeared to prove nothing. | `activity-zoom-visual-200.png`, `activity-zoom-layout-640.png` | evidence quality | **Rejected** (see 13) |

## Fixes

### 1. One counts scale per level; the window line only where it differs

Root cause: `work_observation()` printed the bounded window's counts unconditionally, while the
entry's summary line already printed the transaction's device totals and the hero printed the
session's totals. On the working fixture the three lines carried the same three numbers.

The page now keeps one scale per level. The hero's line is labelled `Session totals` (muted label,
`— ` separator) and states the session's receipts plus observed writes. The entry's line stays the
transaction's totals with its duration and receipt link. The window line is printed **only when the
window's counts differ from the totals above it** — i.e. when a receipt's totals and the bounded
rows genuinely disagree (the refused fixture, an older run with rotated rows). When they agree the
line is omitted, because the rows beside it are the window evidence and the receipt block and footer
already state the scope. An unretained transaction's summary line already says `<n> calls in this
window`, so its window line appears only for observed failures/refusals, which the summary cannot
carry. `http::tests::activity_process_effects_follow_real_execution_and_policy` now asserts both
sides of that rule against a real MCP execution path.

Proof: `activity-working-1280.png` after shows exactly two count lines (session totals under the
goal, transaction totals in the entry) and no standalone observed-window repeat;
`activity-refused-1280.png` keeps `Observed in this window: 1 call · 1 failure · 1 refused` because
there the numbers differ and the difference is the evidence. Rust:
`activity::tests::counts_are_printed_at_one_scale_unless_the_window_differs`.

### 2. Zero reads neutral; a non-zero failure/refusal reads as a problem

Root cause: `.receipt-pending` carried `color:var(--error)` and was used for the working
transaction's zero case (`0 failures so far · 0 refused`) and for an unretained group's
`1 call in this window · 0 failures`.

A clean working transaction now says `No failures or refusals so far.` in a new muted
`.receipt-clear`; the error `.receipt-pending` is used only when a failure or refusal is non-zero.
The unretained block prints `1 call in this window` in the muted class and adds
`<span class="receipt-alert">` only for non-zero observed failures. The error colour still appears
where it belongs: `.current-refusal`, `.receipt-drift`, a non-zero failures-so-far line.

Proof: `activity-working-1280.png` after — the Left block reads calm; `activity-refused-1280.png`
after keeps the refusal line in the error colour because `1 refused` is real. Rust:
`counts_are_printed_at_one_scale_unless_the_window_differs` asserts both classes and their text,
and `an_unretained_window_failure_is_alerted_inside_the_calm_call_count` pins the
`.receipt-clear` / `.receipt-alert` split for an unretained transaction with observed failures.

### 3. `Abort transaction` is a deliberate, destructive control

Root cause: `txn_abort_form()` rendered a native `<button>` with no class and the surface had no
`.txn-abort` rule at all; the consequence sentence was ordinary body text above it.

The form is now a danger block on the activity surface: recessed background, neutral border with a
2px `--danger` left rule, the consequence sentence in the muted body face, and a danger-outlined
submit button at the product's `--control-h` (32px on desktop; the shared
`@media (max-width:700px)` rule raises it to 40px at 390) that fills `--danger-soft` on hover. The sentence is bound to the button with
`aria-describedby` (`txn-abort-hint-<id>`), so the consequence is announced before the press. The
form stays exactly one native POST to the same action with the same `panel_token` field — no
confirmation dialog, no JavaScript, so the Owner's one action stays one action and the acceptance
interaction contract is untouched. `.txn-abort` lives in the activity surface's own stylesheet, not
in the shared token block, so no other page changes.

Proof: `activity-working-1280.png` after (block + outlined danger button),
`activity-working-390.png` after (button keeps the product's control height — `--control-h` is
32px on desktop and 40px under the shared 700px breakpoint — and the hint wraps inside the block),
`activity-forced-colors-390.png` after (border and button remain visible). Rust:
`activity::tests::the_panel_activity_ledger_offers_owner_abort_only_for_retained_working_transactions`
asserts `class="txn-abort"`, the hint id and `aria-describedby`. The real-Chrome interaction
`activity-abort-native-post-and-closed-record` (added in this revision; see Coverage) asserts the
native POST contract, a controlled refusal, and the accepted abort's closed record.

### 4. The ledger's label establishes its level, and does not claim ended work is current

Root cause: `session_ledger()` rendered a `<p class="ledger-group-head">` containing
`Current work · Session <id> · <holder>`; the id and holder were already stated in the goal meta
(`Goal set by … · pty <id> · live · holder …`) and repeated in the Device sessions rail.

The head is now an `h2` (the same level and style as the "Machine" and "No session recorded" group
heads) reading simply `Transactions`. The session id and holder stay in the goal meta and rail,
where they are already stated once; `Current work` no longer describes a committed or aborted
transaction, which is exactly what the closed-failure and aborted fixtures rendered.

Proof: `activity-closed-failure-1280.png` and `activity-aborted-1280.png` after show `Transactions`
above an entry whose chip says `committed` / `aborted`. Rust:
`activity::tests::the_ledger_labels_the_transactions_without_calling_ended_work_current` covers all
three states.

### 5. The page title keeps the page-title size in every state

Root cause: `.goal-title.none, .goal-none, .goal-missing` shared a 13px/500 body-face rule, so in
the unavailable-goal and no-goal states the `h1` was smaller than the 18px section headings below
it. The missing-session state rendered at page scale only because the shared `.local-workspace h1`
rule in `device/ui/src/lib.rs` won `font-size` by specificity (0,1,1 over 0,1,0) — an accident the
first revision of this record described wrongly as "keeps its own 13px error line".

The intended behaviour, now stated by the code and this record: **every no-session state's `h1` is
the page title at the page-title scale; the missing-session state is additionally the error
colour.** There is no smaller "alarm line" variant.

The first revision's implementation did not achieve that. It grouped the missing state into
`.goal-title.none, .goal-none, .goal-missing` — but **a selector list does not pool specificity**:
only `.goal-missing` matches that `h1`, so its specificity stayed (0,1,0) and `font-size` still came
from the shared `.local-workspace h1` (0,1,1). The pixels looked right only because both rules
declared the same `--fs-xl`; the accidental dependency the revision claimed to remove was still
there. The fix scopes every variant under `.goal` —
`.goal .goal-title, .goal .goal-none, .goal .goal-missing` — so each selector is (0,2,0) and wins
the scale from the activity surface itself, with `.goal .goal-missing` adding only
`color:var(--error)`.

Pinned two ways, deliberately:
- Rust `rule()` assertions (`a_missing_session_is_the_page_title_and_the_record_still_offers_its_sessions`)
  require the winning selector `.goal .goal-missing` to carry `font-size:var(--fs-xl)`, require the
  sibling scoped selectors to carry it too, and reject the old losing list and any bare
  `.goal-missing` rule. This test detects a selector-specificity regression even while the shared
  rule happens to declare the same value — the exact failure mode that slipped through.
- The real-Chrome visual matrix now measures the rendered `getComputedStyle(h1).fontSize` for every
  Activity fixture at 390/1280/1440, stores it in the case metrics (`h1FontSize` /
  `h1FontSizeToken`), and fails the case unless it equals the computed `--fs-xl` token. This is the
  rendered proof that the title's value is the product token and did not move — all 33 Activity case
  captures measure `28px` against a `28px` token — but it proves the *value*, not which rule supplied
  it: the shared `.local-workspace h1` declares the same token, so the pre-fix stylesheet would also
  satisfy this check. Ownership is proven by the scoped selectors plus the Rust `rule()` test, and
  failure to own the selector is caught there even while the rendered value stays 28px. The 33
  Activity fixture captures (and the 11 `*-menu-open` captures) in `/tmp/activity-css/device-ui-lkO9u1/`
  are byte-identical to the pre-fix `/tmp/activity-gaps/device-ui-Uvj3Zt/` run (e.g.
  `activity-working-1280.png` sha256 `2bb0649a…`, `activity-missing-session-1280.png` sha256
  `096c84e6…`); live interaction screenshots are excluded for the reason above.

Proof: `activity-closed-failure-1280.png` (before: 13px title above an 18px ledger title; after:
28px state title above the Transactions label), `activity-no-goal-1280.png`, and the new
`activity-missing-session-1280.png` / `-390.png` / `-1440.png` captures at page scale in the error
colour.

### 6. Session totals include failures

Root cause: `SessionTotals` summed transactions, calls, refusals and files written but not
failures, so a session's top line could read all-clear while its only transaction was committed
over a failed call.

`SessionTotals::failures` is summed from each retained receipt (`group.failures`) or from the
observed window for an unretained group, and the line now reads
`Session totals — 1 transaction · 1 call · 1 failure · 0 refused · 0 files written`. The title
attribute and the visible footnote both name calls, failures and refusals as receipt totals.

Proof: `activity-closed-failure-1280.png` after. Rust:
`activity::tests::the_goal_totals_are_the_sessions_own` asserts the full line including the
`Session totals` label, and now sums **non-zero** receipt failures
(`2 transactions · 4 calls · 3 failures · 1 refused · 1 file written`) so a zero-only sum cannot
mask a broken field.

### 7. The refusal callout explains the model instead of printing a second count vocabulary

Root cause: the callout printed `(n) refused · (m) failures recorded for this work` using the
receipt/registry counters while the window rows and the removed observed line used the row
vocabulary (`failed` for a refused row), so `1 refused · 0 failures recorded` sat beside
`1 call · 1 failure · 1 refused` and a visible failed step.

The callout now says `1 refusal recorded for this work. A refused call never reaches the command.`
— the count the receipt actually holds, plus the reason a refusal is not a failed call that ran.
It therefore explains the difference between the entry's receipt totals and its window rows instead
of contradicting them. Nothing about the row or the receipt is reworded.

Proof: `activity-refused-1280.png` and `activity-refused-390.png` after.

### 8. An unreadable record says what it cannot know

Root cause: `ledger_rail()` printed `No session on this machine.` for every empty session list,
including the unreadable-audit state where the session list is unknown, not empty; and the
unreadable body was only an `h1`, because the explanatory sentence lived in
`session_ledger()`, which is not drawn when no session is selected, and in the collapsed
All-activity disclosure.

The goal block now adds the consequence sentence under the unreadable title:
`The device's audit could not be read, so this page cannot say what the session did.` The rail's
empty-list line is state-aware: unreadable → `The session list is unavailable — the record is
unreadable.`; a readable record with rows but no named session → `No session is named in this
record.`; a readable empty record keeps `No session on this machine.` (which the `h1` already
qualifies as "nothing has been run yet").

Proof: `activity-unreadable-1280.png` after, and `activity-orphan-1280.png` after for the
rows-but-no-session copy. Rust: `activity::tests::an_unreadable_record_says_the_session_list_is_unknown`.

### 9. 390px ledger line: status row above the title

Root cause: `.ledger-line` is a wrapping flex row (`time`, `purpose`, `chip`, `spark`, `meta`); at
390 the time fits, the purpose wraps to the rest of the line, and the chip and spark are pushed to
their own line between the title and the count metadata — the state badge read as an orphan.

Under `max-width: 600px` the line is a three-column grid: row 1 holds the time, the state chip and
the step spark; row 2 the purpose across all columns; row 3 the duration/counts/receipt link. The
desktop layout is untouched.

Proof: `activity-working-390.png` before (title / `working` / counts) vs after
(`14:22  working  ●` status row, then the title, then the counts); the same on
`activity-closed-failure-390.png`; `activity-zoom-layout-640.png` confirms the single-column reflow
above the breakpoint. No test pins CSS; the real-Chrome 390 fixtures are the proof.

### 10. Group heading and group note are separate lines

Root cause: `other_activity()` rendered `<h2 class="ledger-group-head">No session recorded
<span class="ledger-group-note">the audit kept the work, not its scope</span></h2>` (and the same
pattern for `Machine`), so the note concatenated with the heading and the heading's accessible name
became a run-on sentence.

The note is now its own `<p class="ledger-group-note">` line ("The audit kept the work, not its
scope." / "The console, the panel, the install door — and receipts from before this rule."), with a
negative top margin to keep the pair reading as one block above the entries. The `h2` is a clean
heading again.

Proof: `activity-orphan-1280.png` after. Rust: `an_orphan_group_says_receipt_not_retained` asserts
the heading and note markup.

## Coverage added in this revision

The first revision's record claimed coverage the captures did not have. This revision adds it:

1. **Missing-session Activity state.** `activity-missing-session` is a new fixture in
   `device/device/src/http.rs` and a new real-Chrome case: `activity-missing-session-390.png`,
   `-1280.png`, `-1440.png`, each with its semantic tree, layout/a11y audit and open-navigation
   capture. The state is real: `?session` names an id the record does not know, so the h1 states it
   at page scale in the error colour, the known session stays reachable in the rail, and a `?txn`
   that belongs to another session says where it belongs ("Open its session ledger") instead of
   pretending the record is empty. The semantic expectation is the one h1
   `Session session-fixture-missing is not in this record.`; the fixture manifest contract test now
   asserts 21 fixtures plus this state's marker. Rust:
   `a_missing_session_is_the_page_title_and_the_record_still_offers_its_sessions`.
2. **Renderer branches that had no test.** `an_unretained_window_failure_is_alerted_inside_the_calm_call_count`
   covers the `.receipt-alert` branch (unretained transaction with observed failures); the Machine
   group note assertions were added to `a_device_scope_transaction_sits_in_the_collapsed_other_activity`;
   and `the_goal_totals_are_the_sessions_own` now sums non-zero receipt failures.
3. **The destructive Owner action in a real browser.** The 34th interaction,
   `activity-abort-native-post-and-closed-record`, drives the live Activity page. It captures the
   working transaction's form contract (native POST to `/api/panel/txns/<txn>/abort` with exactly
   one urlencoded `panel_token` field equal to the page meta token), answers the real POST with a
   controlled `403 {"error":"unauthorized"}` and asserts the refusal is surfaced while the record
   stays working with its control still offered, then lets the device answer the identical POST and
   asserts the aborted receipt is the response document and the returned page shows
   `data-state="aborted"`, the receipt's `Reason: ended from the device panel`, and no abort
   control. Recorded observations: `nativePost`, `tokenField`, `refusalSurfaced`,
   `refusalKeptWorking`, `acceptedState=aborted`, `closedOnPage`, `receiptUpdated`.

## Rejections (kept as-is, with reason)

### 11. `activity-multi-long` repeats an adversarial goal/holder string

The fixture repeats one 33-character string ten times in the goal, sets the holder to the same
string, and repeats it as the transaction purpose. After this pass the string still appears in the
`h1` goal, the goal-meta holder, the entry purpose, the Said quote and the rail holder. Those are
five different roles (title, attribution, purpose, the author's own words, session attribution),
and the product model requires each: the goal is the document title, the purpose is the
transaction's claim, Said shows the claim in the author's words, the holder is who holds the
session. The ledger-head repeat was removed by finding 4 (390 height 5,890 → 5,444px). Clamping
or ellipsising the holder would hide attribution; no horizontal overflow or clipping occurs at
1280, 1440 or 390 (`overflow-wrap:anywhere`), and the gate measured the same 4.716 minimum text
contrast. Rejected for the same reason the panel pass rejected truncating audit-derived tokens.

### 12. Forced colours drops the decorative dots

Under `forced-colors: active` the background-only dots disappear: the ledger spark (an
`aria-hidden` per-step summary), the session dot and the breadcrumb dot. Every state they decorate
is also stated in words on the same page — the entry chip says `working` / `committed` / `aborted`,
the rail says `not live` for a session that is not, the goal meta says `live` / `not live`, and the
release line says `live` / `stale · record unreadable` in a `role="status"` region. No information
is lost, and the Activity page's focus rules already switch to `CanvasText` in forced colours.
Rejected rather than adding `forced-color-adjust` paint overrides for decoration.

### 13. The 200% "visual" capture and the 1280 capture

In the **before** capture `activity-zoom-visual-200.png` and `activity-working-1280.png` were
byte-identical — both sha256 `42a244293e792c09c41888af1c76b51340fb7f31b80a2fd6506c4e8b24464880` —
which is what prompted this rejection. That identity is a before-capture fact only: in the after
capture the two files differ (`activity-zoom-visual-200.png` sha256
`e590c8fa8569dfac73654ded55b39cbe9259ef8de67eec4b8fe66d8ddcce6958`; `activity-working-1280.png`
sha256 `2bb0649aa439715d1f71e37ffcbea539be0efe4c9cb10076da4a2a3bf9669c06`), because page scale
changes the captured raster. Either way the artefact is not layout evidence: the gate sets
`Emulation.setPageScaleFactor({pageScaleFactor: 2})` and captures the layout viewport, and page
scale does not change layout. The real 200% reflow evidence is `activity-zoom-layout-640.png`
(a 1280 CSS-pixel window at 200% zoom has a 640 CSS-pixel layout viewport): it shows the
single-column reflow with no clipping, and the gate's `zoom` audit asserts
`visualViewport.scale === 2`. The gate script was not changed to make this pass; this rejection is
kept, and the version of this claim in the first revision is the part the review corrected.

## Verification

| Gate | Result |
| --- | --- |
| `cargo fmt --manifest-path device/Cargo.toml --all -- --check` | exit 0 |
| `cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings` | exit 0 |
| `cargo test --manifest-path device/Cargo.toml -p summrise-device` | 994 passed, 0 failed, 2 ignored (bin) + all integration targets green |
| `node --test scripts/*.test.mjs` | 224 passed, 0 failed |
| Real Chrome acceptance (fresh output dir) | `driver.exit=0`; **status pass**, 63/63 cases, 34/34 interactions, evidence `/tmp/activity-css/device-ui-lkO9u1` (same artefacts as the pre-fix `/tmp/activity-gaps` run) |
| Real-Chrome text contrast (measured by the gate across all 63 cases) | minimum 4.716:1, unchanged from the before capture |

Run note: during the `a203b6e3` evidence runs, `panel-workspace-keyboard-scroll` (`ArrowUp did not
move the focused region`) failed intermittently (3 of 7 runs). That interaction runs against the
panel workspace page, which this pass does not touch: the only `panel.rs` change is the
Activity-only `txn_abort_form` helper, which the panel page never renders, and the panel workspace
SSR (`panel_workspace.rs`) and its stylesheet are unmodified. The flake was diagnosed and fixed
separately, test-side, at `c4d54cca` (each keyboard scroll is settled on its region's `scrollend`
before the next key; no timeout was widened and no assertion relaxed). This revision's gate run
passed `status pass`, 63/63 cases and 34/34 interactions on its second attempt: the first attempt
failed only the new interaction's own assertion on the request `content-type`; that header turned
out not to be a reliable signal from the driver's request pause, so the assertion now checks the
urlencoded body the form actually sends (method, path, exactly one `panel_token` field) — the
stronger contract. No gate threshold, existing assertion or fixture expectation was changed to
reach a pass.

## Review status

Round 1 — independent review of `a203b6e3`: product changes **Approved**; the review raised four
record inaccuracies and three evidence gaps. This revision closes them: the four claims are
corrected above, and the three gaps are covered by a new fixture + real-Chrome case, new unit
tests, and a new real-Chrome interaction (see "Coverage added in this revision").

Round 2 — re-review of the first revision: one **Medium**, and it was right. The attempt to state
the missing-session `h1` scale "explicitly" reused the grouped selector
`.goal-title.none, .goal-none, .goal-missing`; a selector list does not pool specificity, so the
missing state was still (0,1,0) and still owed its `font-size` to the shared `.local-workspace h1`
— the record's claim was still false and its new test only compared rule strings. The fix scopes
every variant under `.goal` (`.goal .goal-title, .goal .goal-none, .goal .goal-missing`, each
(0,2,0)) and the pin is now two-sided: the `rule()` test rejects the losing grouping and the
real-Chrome matrix measures the rendered `28px` at every width. The parent agent's review is the
remaining gate before merge.

## Observations for a later pass (pre-existing, not changed)

- The abort form is one native POST to `/api/panel/txns/:id/abort`, and the browser renders the
  endpoint's JSON receipt after the click rather than redirecting back to `/activity`. That is
  pre-existing behaviour; the new interaction asserts it as the contract instead of changing it,
  so it is recorded rather than silently redesigned.
- A working transaction's entry line prints the registry's counters (the store's live counts),
  while the window rows can name a slightly different notion of "call" for a refused attempt
  (`0 calls · 1 refused` beside `1 call · 1 failure · 1 refused`). The callout now explains why a
  refusal is not a call that ran, and the window line appears only when the two disagree; unifying
  the two vocabularies would be a product-model change, not a visual one.
