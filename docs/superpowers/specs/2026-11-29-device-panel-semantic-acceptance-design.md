# Device Panel Semantic Acceptance V1

Date: 2026-11-29
Status: implemented. The acceptance is evidence-only, but building it surfaced three real product
defects, fixed in the same wave: announced audit notes were below the key-text floor, an empty
Session view claimed a device-wide absence, and a named-but-absent Session made an unprovable
emptiness claim. Those are recorded at the end of this document; everything else here describes the
gate, not a product change.

## Intent

Borrow Rune's semantic-tree evidence model without importing its renderer or test policy. Summrise already has real-Chrome screenshots, layout measurements, and interaction assertions; this adds a stable, privacy-bounded description of what the page exposes to assistive technology and automation.

## Non-goals

- No new browser engine, runtime dependency, or React consumer.
- No product behavior change on purpose. The three fixes above were corrections the gate proved
  necessary, not features; each is scoped to the panel's note text and type size.
- No replacement for existing pixel/layout/interaction/security tests.
- No raw terminal bytes, input values, page contents, URL queries, tokens, file contents, or environment in artifacts.
- No declarative `--script` runner in V1; role/name tree capture and assertions only.

## Schema

`SemanticTreeV1` is a flat node list:

```text
schemaVersion = 1
route = { path, hash? }
viewport = { width, height }
focus = { id, role, name } | null
nodes[] = {
  id, parentId?, role, name,
  selected: boolean | null,
  pressed: boolean | null,
  expanded: boolean | null,
  disabled: boolean,
  hidden: boolean,
  focusable: boolean,
  live: "off" | "polite" | "assertive" | null,
  level: number | null
}
```

Identity precedence: `data-semantic-id`, then existing DOM `id`, then a deterministic role/name/ordinal fallback. Names come from ARIA label/labelledby, alt, heading/link/button/summary text, or bounded status/alert text. Inputs and textareas never contribute their value. Options inside `#browser-targets` retain role/selection state but never expose remote title/URL labels. Terminal/xterm, canvas, pre, script/style, hidden/inert/aria-hidden subtrees contribute no text. `aria-selected` and native option selection populate `selected`; `aria-pressed` populates the dedicated `pressed` fact and never overloads selection.

## Capture

Add a self-contained `captureDeviceUiSemanticTree()` in `scripts/device-ui-semantic.mjs`. The browser driver serializes the function with `toString()`, so the capture body cannot reference module scope. It must fail closed with `{schemaVersion:1,captureError:"semantic-capture-failed"}` rather than return partial sensitive data.

Add Node-side `checkDeviceUiSemanticTree(tree)` to validate schema, unique ids, parent references, role/name bounds, closed live vocabulary, privacy-sensitive field absence, and the same sensitive-text policy as capture across route path/hash, focus id, node ids, and names. Matching is boundary-aware: credential keys, assignments, Bearer values, delimited token-like fragments, and camelCase credential fragments fail closed, while benign words such as “Secretary” and “Tokenized” pass.

Expectations may include `exclusiveGroups`, each an array of at least two canonically distinct semantic facts where at most one fact may be present. Duplicate facts within a group are malformed expectations, so one matching node cannot falsely satisfy two group members. No shipped preset uses a group for the audit notes: the missing-Session preset forbids both emptiness notes outright, because a requested-but-absent Session cannot prove either scope's absence.

## Acceptance integration

For every existing visual fixture and viewport, the real-Chrome driver captures and validates the tree, writes `<case>-<width>.semantic.json`, and links it from the case result. Required semantic assertions cover:

- one main landmark and the expected page heading;
- AI activity and Live view regions;
- Session selector and Machine work/current Session selection;
- Terminal/Browser/Files tab roles, selected state, and disabled Files state;
- Browser controls and live status regions when Browser is visible;
- Follow current pressed state;
- missing/unreadable/empty audit states remain distinct; an empty Session view says its own scope ("No call has been recorded for this Session.") rather than claiming the device recorded nothing, and a named-but-absent Session shows no emptiness claim at all;
- no sensitive field names or raw terminal/input content in the artifact.

The existing screenshot, layout, keyboard, network, and interaction gates remain unchanged.

## CI

Run the semantic helper unit tests with the existing device UI Node tests. The real-Chrome acceptance remains an ignored local/controlled gate because CI cannot start a browser job in this repository.

## Failure policy

A malformed tree, duplicate id, missing required role/name, sensitive field, or capture error fails the corresponding acceptance case. Diagnostics name the semantic check only and never echo captured text.

## Product defects the gate surfaced

The acceptance was written first against the product as it renders, so its failures are evidence about
the product, not about the expectations:

1. `role="status"` audit notes were 12px while the panel's own accessibility contract holds announced
   text to a 13px key-text floor. The rule now applies to `.workspace-note[role]` only; the
   unannounced bounded/metadata note keeps the smaller size.
2. A selected Session with no calls in the window said "No call has been recorded on this device."
   while the device held other Sessions' calls. The note now names the view's scope.
3. A requested-but-absent Session rendered the same device-wide sentence although nothing about the
   device could be concluded. It now shows only the substitution alert and no emptiness note.

The capture also gained the `article` role: the Activity page's primary column (`Session work`) is real
markup, and the V1 role map had omitted it, which had made the region invisible to the gate.
