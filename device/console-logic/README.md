# console-logic — the console page's decisions, in Rust

The console page is React for rendering; its **pure decisions are Rust**, compiled to one wasm module
and called through a thin TypeScript seam (`device/console-page/web/src/logic.ts`). This crate is the
seam's other end: no DOM, no fetch, no clock of its own.

## What lives here

The first family is formatting: `short_id` (the fleet's 12-character id), `age` (the one "seen 3h
ago" vocabulary) and `retry_sentence` (the sentence a reconnected link gets). Each function is a
**mirror** of the TypeScript it replaced, including JS's UTF-16 `slice` and `Math.round` semantics,
because a boundary that only matches on the easy input is a guess.

The second family is the entry-identity gate (brief C3-7, web half): the `entry_identity_*`
functions mirror the pure decisions of `device/console-page/web/src/entryIdentity.ts` — document
validation against nonce/host, the canonical signed message, host normalization, pin parsing, the
nonce gate, and the signature/TOFU state machine, blocked sentences included. The TypeScript keeps
the side effects only: fetch, nonce minting, WebCrypto verification, `URL` host parsing and
storage. Equivalence is pinned three ways that must agree: the Rust unit tests, the pre-existing
`entryIdentity.test.ts` suite (now running through wasm), and `entryIdentityWasm.test.ts`, which
runs the verbatim pre-migration logic as an oracle against the wasm over the same case tables.

The third family is the rest of `format.ts`/`age.ts`: the `format_*` functions mirror the comma
grouping (JS `String(number)` spelling and its grouping regex included), the local/UTC clock and
date spellings, the coverage and calls clauses, `seenAgo`, `lastHeardMs`, `presenceText`,
`shortDeviceName`, and the three duration spellings (`age`, `compactAge`, `spanText`). Reading a JS
`Date`'s local and UTC components is the platform calendar conversion and stays at the `logic.ts`
seam (with the invalid-time `RangeError` `toISOString()` threw); `getTimezoneOffset()` truncates to
whole minutes, so local time is never reconstructed from an offset. Equivalence is pinned the same
three ways: Rust unit tests, the pre-existing `format.test.ts`/`age.test.ts` suites now running
through wasm, and `formatAgeWasm.test.ts` running the verbatim pre-migration logic as an oracle.

The fourth family is the session/live-activity merges: the `session_spine_*` functions mirror
`sessionSpine.ts` whole — row classification (published kind first, legacy fields second),
grouping with orphan adoption, goal dividers, counts, and the header/receipt-parts/drift/
group-end sentences — and the `live_activity_*` functions mirror the pure halves of
`liveActivity.ts`: line/started/device-event/reset frame parsing, the dropped-line count, the
finished id, the device-line derivation and the running-call cut. Both speak JSON text across
the seam (absent vs `null` included); the spine answers with row/group indexes so the shell
returns the caller's own row objects. The TypeScript keeps only the subscription: `EventSource`
wiring, `JSON.parse` of frame text, and `Date.parse`/`Date.now` where a device line's clock
falls back to the page's. Equivalence is pinned the same three ways: Rust unit tests, the
pre-existing `sessionSpine.test.ts`/`liveActivity.test.ts` suites now running through wasm, and
`sessionSpineWasm.test.ts`/`liveActivityWasm.test.ts` running the verbatim pre-migration logic
as an oracle over the same tables.

The fifth family is the principal canonical bytes (the pure half of
`device/console-page/web/src/principal.ts`): `principal_assertion_message_json`,
`principal_holder_proof_message_json` and `principal_canonical_json` mirror the exact bytes the
workspace root signs and the holder signs/hashes — field joins, JS `String(number)` spellings,
canonical-JSON key sorting by UTF-16 code units and `JSON.stringify` string escaping. The shell
stringifies its typed input across the seam and keeps every side effect: WebCrypto key
generation, signing and SHA-256, randomness, and the holder/assertion module state. Equivalence
is pinned the same three ways: Rust unit tests, the pre-existing `principal.test.ts` suite now
running through wasm (its Ed25519 verification signs the wasm's holder-proof message), and
`principalWasm.test.ts` running the verbatim pre-migration logic as an oracle.

The sixth family is the terminal delivery classification (the pure half of
`device/console-page/web/src/terminal.ts`): `terminal_classify_body_json`, `terminal_not_json`,
`terminal_default_delivery` and `terminal_tool_failure` mirror every sentence and delivery
certainty for a `/mcp` answer, with JS truthiness, trim and UTF-16 length semantics included.
The shell keeps `fetch`, the text read, `JSON.parse` and `ToolError` identity. Equivalence is
pinned the same three ways: Rust unit tests, the pre-existing `terminal.test.ts` suite now
running through wasm, and `terminalWasm.test.ts` running the verbatim pre-migration logic as an
oracle over the same tables.

The seventh family is the API answer classification (the pure half of `api.ts`'s `call`):
`api_call_decision_json` decides `NoAnswer`'s sentence and `HttpError`'s status/code/additive
message, and `api_audit_day_guard_json`, `api_audit_export_error_json` and
`api_audit_export_filename` decide the two special reads' own facts. The shell keeps `fetch`,
the text read, the generic success body's `JSON.parse` and the error classes' identity.
Equivalence is pinned the same three ways: Rust unit tests, the pre-existing
`api.test.ts`/`audit-export.test.ts` suites now running through wasm, and `apiWasm.test.ts`
running the verbatim pre-migration logic as an oracle over the same tables.

The eighth family is the session-activity vocabulary: the `session_activity_*` functions mirror the
attribution and outcome decisions of `sessionActivity.ts` — the session a row names (its own field
first, then the call's evidence), the actor a record proves (the console is You, a client is its
token or a bare Client, an absent caller is Unattributed), the identity two writes must share to be
one typed line, a finished row's tone, its outcome in the spine's closed vocabulary, and a holder's
label. `session_activity_derive_json` is the rail's whole derivation: scoping to one device and
session, withholding and counting sessionless calls, the finished and running row shapes, ANSI
stripping for typed input, the snapshot/stream write dedupe and the 2 s typed-line coalescing. They
speak JSON text across the seam and take the token-name map as a JSON object; the TypeScript keeps
the types and passes its own write-burst bound, so that policy number has one source. Equivalence
is pinned the same three ways: Rust unit tests, the pre-existing `sessionActivity.test.ts` suite now
running through wasm, and `sessionActivityWasm.test.ts` running the verbatim pre-migration logic as
an oracle.

The ninth family is the Machine tab's update card: `update_card_rows_json` mirrors `updateRows` in
`updateCard.ts` — the applied/running/target/outcome/rollback rows, the one comparison with the
release (`versionText`, including the dotted-version parser and equality rules), the `before this
start` qualification, the verdict fallback through the start line, and the check/channel rows. A
moment row answers `{key, label, atMs}` instead of text: the local calendar conversion is the one
thing a wasm module cannot do, so the shell spells the date, clock and exact instant with the JS
`Date` it alone can read. The TypeScript keeps the types and that conversion; `release` crosses as
JSON plus a `release_read` flag so "not read yet" and "no release" stay different answers.
Equivalence is pinned the same three ways: Rust unit tests, the pre-existing `updateCard.test.ts`
suite now running through wasm, and `updateCardWasm.test.ts` running the verbatim pre-migration
logic as an oracle.

The tenth family is the version vocabulary (`versions.ts`): `versions_below_json`,
`versions_relation_json` and `versions_equal_json` are the dotted-version parser and its three
answers (missing trailing zeroes equal, an unknown side never a cue), and
`versions_fleet_newest_json`/`versions_release_target_json` are the one currency Home's attention
block and the Machine tab share. Values cross as JSON (`null` for absent, which the parser treats
exactly as `undefined` did); the TypeScript keeps only the public types and the delegation, so
every caller reads wasm. Equivalence is pinned the same three ways: Rust unit tests, the
pre-existing `versions.test.ts` suite now running through wasm, and `versionsWasm.test.ts` running
the verbatim pre-migration logic as an oracle over every version pair and fleet table.

The eleventh family is the machine's own record on the page (`machineRows.ts`): the `machine_*`
functions decide which journal summaries are drawable (only a call's outcome, only from a door the
console never proxied), build the timeline rows with the same call sentence the live rows use, and
merge them with the console's without drawing one call twice (the trace is the join, the composite
key the fallback), plus the footer's counts and its one sentence. The shell resolves
`Date.parse(row.ts)` and `Date.now()` and sends each summary as a `{row, tsMs}` pair: it owns the
platform clock, the decisions stay here. Equivalence is pinned the same three ways: Rust unit
tests, the pre-existing `machineRows.test.ts` suite now running through wasm, and
`machineRowsWasm.test.ts` running the verbatim pre-migration logic as an oracle.

The twelfth family is the Activity range's words (the rest of `auditTime.ts`): the `audit_*`
functions compose the range text and its one sentence, the `datetime-local` value and the range
query, read a range back from two query params, and decide the preset ranges from the local day
starts the shell supplies. A local calendar field set is the platform's
— the shell reads one moment's fields with `Date`'s local methods, the same seam `isoDate` uses
— and everything decided from those fields is here; `URLSearchParams` and `parseDateTimeInput`'s
`new Date(...)` rollover check stay in TypeScript. Equivalence: Rust unit tests, the existing
`auditTime.test.ts`, and `auditTimeWasm.test.ts`'s verbatim oracle over the moment tables.
The Activity window's sentences (the cap/match/hub/loading wording of `activityMerge.ts` /
`auditTime.ts`) live in `src/window_sentences.rs`, moved verbatim out of `lib.rs` and re-exported
at the crate root, so every public path is unchanged.

The thirteenth family is the service namespace (`service-uri.ts`): `service_parse_uri_json`,
`service_door_refusal_json`, `service_name_of_json`, `service_format_uri` and
`service_uri_sentence` decide the v1 grammar (`mcp://<service>`, `panel://<authority>`) case for
case with the pre-migration TypeScript — the closed scheme set, the one service-name rule, the
reserved characters refused in authority order, the door check and the bounded refusal sentences.
`service-uri.ts` keeps the public union types and the structural `isServiceUri` guard. Equivalence
is pinned the same three ways: Rust unit tests, the pre-existing `service-uri.test.ts` suite now
running through wasm, and `serviceUriWasm.test.ts` running the verbatim pre-migration logic as an
oracle.

The fourteenth family is the fleet rows merge (`fleetRecord.ts`): `fleet_contribution_json` and
`merge_fleet_rows_json` decide which of the machines' rows the console's window does not already
hold and the merged time order — the trace as the join, the composite key naming the machine as
the fallback, one row per `(machine, sequence)`, the console's row winning a duplicate.
`fleetRecord.ts` keeps the public signatures and hands back the caller's own list when the merge
appended none. Equivalence is pinned the same three ways: Rust unit tests, the pre-existing
`fleetRecord.test.ts` suite now running through wasm, and `fleetRecordWasm.test.ts` running the
verbatim pre-migration logic as an oracle.

The fifteenth family is the tool catalogue (`capabilities.ts`): `capability_groups_json` and
`capability_filter_tools_json` mirror the grouping and filtering decisions — capability groups in
order, and the tools whose name, description or capability contains the query, case-insensitively.
`capabilities.ts` keeps the public types and signatures. Equivalence is pinned the same three
ways: Rust unit tests, the pre-existing `capabilities.test.ts` suite now running through wasm, and
`capabilitiesWasm.test.ts` running the verbatim pre-migration logic as an oracle.

The sixteenth family is the token scopes and registry merge (`tokenScopes.ts`): `token_scope_json`,
`token_scope_label_json` and `token_merge_rows_json` decide which endpoint a token opens (the
written kind first, then the scope shape, else `unknown`), the Scope cell's words, and the merge's
dedupe and primary order. Two spellings stay at the TypeScript seam: `shortId` is handed over as a
per-id map, and the merge's `localeCompare` tie-break is ICU collation, so the seam stable-re-sorts
with the full old comparator. Equivalence is pinned the same three ways: Rust unit tests, the
pre-existing `tokenScopes.test.ts` suite now running through wasm, and `tokenScopesWasm.test.ts`
running the verbatim pre-migration logic as an oracle.

## Build

```bash
./build.sh          # wasm-pack, wasm-opt -Oz, glue + bytes into the page, freshness stamp
```

The artifact is **committed**: `device/console-page/web/src/wasm/console_logic.js`, `.d.ts`, the
`.wasm`, and `console_logic_bg.ts` (the same bytes gzipped and base64-encoded into the single HTML
the console embeds; the page inflates them with `DecompressionStream("gzip")` at startup).
`build.sh` requires `wasm-opt`; an unoptimized module is far larger than the optimized one, and
nothing downstream re-derives these bytes.

## The gate

`scripts/check-console-logic.mjs` needs only Node and runs in CI's page job via
`scripts/build-web.sh --check`. It re-derives the source stamp and gunzips the inlined base64 back to
the committed wasm; a source edit with no rebuild, or a hand-edited base64, fails. The Rust tests
(`cargo test --manifest-path device/console-logic/Cargo.toml`) pin the JS-parity cases.
