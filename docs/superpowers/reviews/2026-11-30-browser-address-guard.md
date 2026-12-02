# Browser Address guard — product ruling

Date: 2026-11-30
Worktree: `/home/zss/summrise-product/.superpowers/worktrees/device-panel-ai-workspace` (branch `feat/device-panel-ai-workspace`)
Commits: `2d636d54` (test side), `6d2bfcd4` (product side), follow-ups `b7d15f3f` (sequence release +
failed-action test) and `a62cdbd1` (perceivable dirty cue), round-2 follow-ups `34d19610` (empty-edit
release + cue dedupe), `c97a5344` (cue-test robustness) and `95dcd195` (real-input gate interaction),
base `382fdd17`

## How this was found

The real-Chrome interaction `panel-workspace-browser` failed intermittently during a rapid Stop→Open
sequence. Diagnosis separated two facts:

1. **The test was wrong.** Its Close settledness wait compared `#browser-targets option` DOM
   elements against a target id string with `Array.includes`, which is always false, so
   `![…].includes(id)` was always true and the wait returned before Close's refresh had applied.
   Fixed by waiting until the closed id is absent from the option **values**, plus an assertion that
   the Open request on the wire carries exactly the typed marker URL.
2. **The product has a real hazard.** `renderTargets` in `device/device/assets/panel-workspace.js`
   unconditionally wrote `address.value = selected.url` on every live target-list render, so an
   operator typing into the Browser Address field is clobbered by any action refresh. That is what
   let the wrong URL be submitted during the race.

The product hazard was fixed as a separate change, not folded into the test fix.

## Ruling

An operator's edit is authoritative until it has been submitted or cleared:

- A live target-list render, a tab switch, and a blur without edits may only write the Address when
  the field is neither dirty nor focused.
- An `input` event marks the field dirty and advances an edit sequence **unless** the edit cleared the
  field, which releases the guard instead. A dirty field keeps its text across tab switches; the
  selected tab's URL stays visible in the target option, so the difference is explainable.
- An edit whose trimmed value is empty releases the guard rather than locking it: there is no pending
  input to protect, prefill stays focus-blocked while the field is focused, and blurring the released
  clean field re-syncs it to the selected tab. The submit handlers ignore empty values, so nothing
  else could ever release it.
- Only a **successful** Open/Navigate whose captured edit sequence is still current releases the
  field; afterwards the next render re-syncs it to the selected tab. The release token is the edit
  sequence, not the text, so an older success cannot release a newer edit even when that newer edit
  trims to the submitted text. A failed request leaves the field dirty. Blur does not release:
  clicking Open blurs the input before the click handler reads it, so releasing on blur would
  reintroduce the stale-submit hazard.
- Known consequence of the cleared-field rule: after an emptied edit the field is *clean*, so
  clicking Open/Navigate blurs it and the blur prefill re-syncs the selected tab's URL before the
  click handler reads it. That cannot submit a stale typed URL (there is none), but an empty field
  therefore does not produce the "enter an address" feedback a raw empty submit would. Accepted: the
  cleared state is preserved while the field is focused, and the prefill is the documented
  clean-field behaviour.
- While an edit is pending, SSR's empty `span#browser-address-hint` — a visually-hidden polite live
  region described by the input — is filled with the pending-edit sentence; a successful release or
  a cleared edit clears it. The sentence is written only on a clean/dirty transition, so assistive
  technology does not queue one polite announcement per keystroke. It takes no layout space, so an
  untouched field has no decoration and 390/1280 do not move.

## Cost if wrong

If the guard is too strict, the Address stops following tab switches in a way the operator did not ask
for; the selected URL is still visible in the target list, and submitting or reloading restores
tracking. If it is too loose, the operator loses typed input again — the failure this ruling exists to
prevent.

## Evidence

| Gate | Result |
| --- | --- |
| Node workspace tests | 20/20 focused; 213/213 full suite at `6d2bfcd4`; 26/26 focused, 219/219 full at the round-2 tip |
| Rust panel tests | 989 passed, 2 ignored at the round-2 tip; `cargo fmt --check` and `cargo clippy -p summrise-device --all-targets -- -D warnings` clean |
| Real Chrome acceptance | `status pass`, 60/60 cases (`/tmp/address-after/device-ui-UtSUke` at `6d2bfcd4`; `/tmp/address-cue/device-ui-Sy98eA` at the earlier follow-up tip); `60/60` cases and `33/33` interactions at `/tmp/address-round2/device-ui-LRMvFO` at the round-2 tip, zero semantic failures |
| Test-side race | 5/5 serial + 2/2 concurrent green after `2d636d54`; amplified 16/16 rapid pairs |

Review: independent reviewer approved `2d636d54` (test fix, no product change) and `6d2bfcd4`
(product guard), confirming the single remaining `address.value` assignment is inside the guard and
that the six new tests fail when the guard or the release rule is weakened.

## Follow-ups (resolved in `b7d15f3f` and `a62cdbd1`)

- **Failed requests now have a behavioural test — a regression guard, not a caught defect.** The
  non-release-on-failure behaviour was already correct after `6d2bfcd4`; the new test exists so a
  future change cannot silently release a failed edit. Open/Navigate submit through
  `submitOpen(url)` / `submitNavigate(url)`, and the vm harness extracts the real `browserAction`
  runner, so "a failed submission leaves the Address edited and a later live render keeps it" runs
  the real failure path (including that the pending-edit cue stays announced). Its first red was
  missing harness wiring (`selectedSession`), not an exposed product bug.
- **Release uses an edit sequence, not text equality.** Each `input` advances `addressEditSequence`;
  a submission captures it and releases only while it is still current. "an older submission success
  cannot release an Address edit typed after it was sent" types a newer edit that trims to the
  submitted text while a held real action resolves late, and the field stays dirty.
- **The dirty state is perceivable.** `span#browser-address-hint` is an empty, clipped, polite live
  region described by the input; the guard fills it only while an edit is pending and clears it on
  release. It has no ARIA role, so SemanticTreeV1 records no new node and the acceptance presets
  needed no widened fact; the follow-up real-Chrome gate reports zero semantic failures.

## Round-2 follow-ups (resolved in `34d19610`, `c97a5344`, `95dcd195`)

- **An emptied edit no longer locks the guard.** Typing then clearing the Address left it dirty, and
  because both submit handlers early-return on an empty URL the release callback could never fire, so
  the field stopped following the selected tab after a blur. "clearing the Address releases the guard
  and a blur re-syncs it to the selected tab" pins the release path, the focus-blocked live render and
  the blur re-sync.
- **The cue no longer rewrites per keystroke.** `syncAddressCue` compares the live region's current
  text and writes only on a clean/dirty transition; "the Address cue writes only on clean/dirty
  transitions, not every keystroke" counts writes through an instrumented live region.
- **The real-Chrome gate now exercises the dirty guard.** The held-Stop interaction types its Open
  URL through CDP `Input.insertText` (the guard needs a real `input` event; `element.value =` fires
  none), asserts the cue filled, leaves and re-enters the Browser pane so a live target-list render
  must keep the edit, then asserts the queued Open carries the typed URL and the success releases the
  cue. All prior assertions in that interaction are kept; no interaction was added, so the gate still
  reports 33 interactions.
- **The cue test no longer depends on attribute order.** It asserts the id/class/aria-live attributes
  as a set, requires the span to ship empty and carry no `hidden`, and rejects
  `display:none`/`visibility:hidden` in the cue rule so a future style cannot silently remove the
  live region from the accessibility tree.
