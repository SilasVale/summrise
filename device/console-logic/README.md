# console-logic — the console page's decisions, in Rust

The console page is React for rendering; its **pure decisions are Rust**, compiled to one wasm module
and called through a thin TypeScript seam (`device/console/web/src/logic.ts`). This crate is the
seam's other end: no DOM, no fetch, no clock of its own.

## What lives here

The first family is formatting: `short_id` (the fleet's 12-character id), `age` (the one "seen 3h
ago" vocabulary) and `retry_sentence` (the sentence a reconnected link gets). Each function is a
**mirror** of the TypeScript it replaced, including JS's UTF-16 `slice` and `Math.round` semantics,
because a boundary that only matches on the easy input is a guess.

The second family is the entry-identity gate (brief C3-7, web half): the `entry_identity_*`
functions mirror the pure decisions of `device/console/web/src/entryIdentity.ts` — document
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

The fourth family is the principal canonical bytes (the pure half of
`device/console/web/src/principal.ts`): `principal_assertion_message_json`,
`principal_holder_proof_message_json` and `principal_canonical_json` mirror the exact bytes the
workspace root signs and the holder signs/hashes — field joins, JS `String(number)` spellings,
canonical-JSON key sorting by UTF-16 code units and `JSON.stringify` string escaping. The shell
stringifies its typed input across the seam and keeps every side effect: WebCrypto key
generation, signing and SHA-256, randomness, and the holder/assertion module state. Equivalence
is pinned the same three ways: Rust unit tests, the pre-existing `principal.test.ts` suite now
running through wasm (its Ed25519 verification signs the wasm's holder-proof message), and
`principalWasm.test.ts` running the verbatim pre-migration logic as an oracle.

## Build

```bash
./build.sh          # wasm-pack, wasm-opt -Oz, glue + bytes into the page, freshness stamp
```

The artifact is **committed**: `device/console/web/src/wasm/console_logic.js`, `.d.ts`, the `.wasm`,
and `console_logic_bg.ts` (the same bytes base64-encoded into the single HTML the console embeds).
`build.sh` requires `wasm-opt`; an unoptimized module is far larger than the optimized one, and
nothing downstream re-derives these bytes.

## The gate

`scripts/check-console-logic.mjs` needs only Node and runs in CI's page job via
`scripts/build-web.sh --check`. It re-derives the source stamp and decodes the inlined base64 back to
the committed wasm; a source edit with no rebuild, or a hand-edited base64, fails. The Rust tests
(`cargo test --manifest-path device/console-logic/Cargo.toml`) pin the JS-parity cases.
