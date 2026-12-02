# Review record — Device Panel Semantic Acceptance V1

Date: 2026-11-29
Plan: `docs/superpowers/plans/2026-11-29-device-panel-semantic-acceptance-v1.md`
Worktree: `/home/zss/summrise-product/.superpowers/worktrees/device-panel-ai-workspace` (branch `feat/device-panel-ai-workspace`)
Range: `f2d36ecb..b2587b44` (plan tasks `f2d36ecb..8b9db6df`, deferred Minors `b2587b44`)

## Task 1 — capture, validator, presets

- Review rounds: 3 fix waves (`18152b6b`, `249773a3`, `99325601`).
- Round 3 scoped re-review: both findings ADDRESSED; one deferred Minor (generic camelCase `Key`
  matching rejects benign `HotKey`/`TurnKey`/`KeyValue`; narrow to sensitive stems).
- Verdict: Approved.

## Task 2 — real-Chrome integration

- Implementer failed mid-run; the controller kept its worktree changes and ran the real gate, which
  found four real defects (key-text floor, capture gap on `article`, false device-wide empty claim,
  wrong observation helper). None were waived; each was fixed in the product or the capture.
- Review round 1 (`cfd13c88`): Needs fixes — 2 High (scoped copy unasserted, missing-Session still
  claimed a device-wide absence), 2 Medium (the `article` region was real markup the capture omitted;
  spec/scope drift), 2 Minor.
- Fix commit `39c1c2b5`: live audit expectations now forbid only the wrong scope, all three audit
  notes are in the shared vocabulary, missing-Session suppresses the note in SSR and in the poll,
  `article` is captured and the `Session work` fact restored, the style rule narrowed to
  `.workspace-note[role]`, and the design record corrected.
- Scoped re-review: all five issues ADDRESSED, no new Critical/Important, Approved. Minors fixed in
  `8b9db6df` (stale exclusive-groups sentence, table-driven live scope matrix).

## Verification at `8b9db6df`

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy -p summrise-device --all-targets -- -D warnings` | exit 0 |
| `cargo test -p summrise-device` | exit 0; 981 passed, 0 failed, 2 ignored |
| `node --test scripts/*.test.mjs` | exit 0; 198 tests passed |
| `node scripts/check-architecture.mjs` | exit 0 |
| `scripts/build-web.sh --check` | exit 0 |
| Real Chrome acceptance | `driver.exit=0`; 60/60 cases, 32/32 interactions, 60 semantic artifacts |

## Whole-plan final review

Verdict: **Ready to merge — YES** (no Critical/High). Whole-plan review written to
`.superpowers/sdd/2026-11-29-device-panel-semantic-acceptance-v1/final-review.md` (gitignored). It
independently re-verified the Chrome evidence (60/60 cases, 32/32 interactions, 60 artifacts, 30/30
with `Session work`, no forbidden fields) and confirmed fail-closed layering and that no existing gate
was weakened. One Medium (stale plan scope) and five Minors followed; the Medium and the code/test
Minors are fixed, and the deliberate exception is recorded below.

## Closed in the follow-up wave

- Generic camelCase `Key` over-match in the sensitive-text predicate — fixed in `b2587b44` (a `Key`
  is a credential only behind a sensitive stem); a parity test now also proves the capture-side and
  module-side predicate copies stay byte-identical.
- `renderWorkspace`'s `!view.missing_session` poll guard — fast unit test added in `b2587b44`.
- Plan scope amendment — the plan now records why product note text/type size changed.
- Driver and preset audit sentences now come from `auditNoteNames` instead of retyped strings.

## Deliberate and deferred

- `panelBrowserExpectation` keeps the two named idle-browser statuses: they are subsumed at runtime by
  the settled-browser counted status, but the preset also feeds unit tests and a future unsettled
  browser view, so removing them would trade a dead path for a hole.
- No deterministic fixture for "selected Session with an empty audit"; the gate forbids the wrong
  scope and enforces the DOM invariant whenever a note appears.
- A browser operation status may retain a remote URL (queries rejected, target-list labels
  suppressed); inside the stated policy but noted as a future tightening candidate.
