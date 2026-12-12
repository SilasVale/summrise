# Rust化 Top1 — entryIdentity decisions moved to Rust/wasm

- Worktree: `/home/zss/wt-rust-entryid`, branch `feat/entry-identity-wasm`, from `main` @ `3d2dbbc9`.
- Cargo target: `/home/zss/.cache/rust-entryid-target` (all cargo runs).
- Scope held: this task only, no subagents, no MCP/device calls, commit without push.

## What moved (pure decisions, now Rust in `device/console-logic/src/lib.rs`)

New `entry_identity_*` wasm exports, mirroring the pre-migration TypeScript branch for branch,
blocked sentences included, first-defect-wins ordering preserved:

| Decision | Wasm export | Was |
|---|---|---|
| Document validation (schema/device/tls-mode/SPKI/host/nonce/`issued_at_ms`/signature) | `entry_identity_validate_document_json` | `validateDocument` |
| Canonical signed message join | `entry_identity_canonical_message` (+ computed in validate) | `canonicalEntryIdentityMessage` |
| Host normalization (JS trim set, bracket/port rules, lowercase) | `entry_identity_normalize_host` | `normalizeHost` |
| Stored-pin parsing (exact shape only, extras ignored) | `entry_identity_parse_pin` | `parseEntryIdentityPin` |
| Pin storage key | `entry_identity_pin_key` | `entryIdentityPinKey` |
| Request-nonce gate (32–128 lowercase hex) | `entry_identity_nonce_decision` | nonce regex in `checkEntryIdentity` |
| Signature outcome gate (verified/unavailable proceed; rejected/failed block) | `entry_identity_signature_decision` | inline in `checkEntryIdentity` |
| TOFU pin decision (store / match / corrupt / device mismatch / SPKI mismatch) | `entry_identity_pin_decision` | inline in `checkEntryIdentity` |

Core logic works on `serde_json::Value` (new pinned dep `serde_json = "=1.0.157"` in
`device/console-logic/Cargo.toml`, lock updated), which mirrors the JS `unknown`
`response.json()` produced: the TS shell `JSON.stringify`s that exact value and passes the text
across; Rust decisions answer JSON text; `device/console/web/src/logic.ts` parses it (the only
place the page knows the wasm seam, as before). `issued_at_ms` keeps JS semantics:
non-negative safe integer (`<= 2^53-1`), canonical rendering identical for every validated value.

## What stayed in TS (side-effect shell, `entryIdentity.ts`)

Fetch + 404/non-200 handling, nonce minting, WebCrypto Ed25519 (`webCryptoVerify`, hex decoding),
`URL` hostname parsing (`hostOfOrigin`), `localStorage` access and guarded reads/writes incl.
their unavailable sentences, and the overall sequencing/order of `checkEntryIdentity`. Public API
of `entryIdentity.ts` is unchanged (same exports, types, verdict shapes).

## Wasm artifact — existing flow, reproduced

`device/console-logic/build.sh` ran unmodified. Environment notes, honestly:

- `wasm32-unknown-unknown` target for toolchain 1.98.1: installed via `rustup target add` (ok).
- `wasm-pack` is not on this box. It is a driver around `cargo build --target wasm32-unknown-unknown`
  + the `wasm-bindgen` CLI, so a local shim performed exactly those two steps with
  `wasm-bindgen-cli 0.2.129` (version pinned by the crate; installed via `cargo install
  wasm-bindgen-cli --version 0.2.129`, exit 0). Everything after that step is `build.sh` itself:
  `wasm-opt -Oz` (binaryen 132 via npm, `WASM_OPT=`), glue patch, base64 inline, freshness stamp.
- Output: `device/console/web/src/wasm/console_logic{,_bg}.{js,d.ts,wasm}` + `console_logic_bg.ts`
  regenerated; stamp `94edf45ecb0bddf0e6dc996ad6d9b128f75bbd9abb962c6e640fcf302e218211`.
- Size: wasm 20,870 B → 87,386 B (41,526 B gz). The growth is `serde_json`; kept deliberately
  because native `cargo test` then covers the full decision tables and JS-`unknown` parity is
  direct. Flagging it here as the known cost of this port.
- Gates: `node scripts/check-console-logic.mjs` → `ok — wasm 87386 B, inlined 87386 B, glue patched`;
  xtask equivalent also green:
  `CARGO_TARGET_DIR=/home/zss/.cache/rust-entryid-target cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- console-logic` → ok, exit 0.

## Equivalence tests

- Rust native (`cargo test --manifest-path device/console-logic/Cargo.toml`, target above):
  **13 passed** — 3 pre-existing formatting tests + 10 new entry-identity tests covering every
  validation branch, precedence, safe-integer boundaries (0, 1.0, 2^53−1 ok; −1, 1.5, string,
  2^53 rejected), host normalization table, pin parse table, nonce bounds, signature gate, TOFU.
- Existing TS suite unchanged and green through the wasm: `src/entryIdentity.test.ts` **13 passed**
  (real WebCrypto-signed fixtures verify against the Rust canonical message).
- New dual-run suite `src/entryIdentityWasm.test.ts` **102 passed**: the pre-migration pure logic
  copied verbatim as an oracle, driven with the wasm-backed candidate over the same tables
  (44 document cases, 15 host cases, 18 pin parses, nonce/signature/TOFU tables) asserting
  deep-equal outputs including sentences and device ids.
- `npx tsc --noEmit` in `device/console/web`: exit 0 (run with the repo `node_modules` linked in
  from the main checkout; removed again afterwards).
- Full web vitest: **2575 passed, 1 failed**. The single failure is pre-existing on clean
  `main` @ `3d2dbbc9` and unrelated (this change does not touch `App.tsx`):
  `src/App.legacy.test.ts` — L3043 (`3d2dbbc9`) changed the legacy `App.tsx` tail to
  `d4231aa0…` without adding it to `ACCEPTED_TAILS`. Evidence: the same test passes in the main
  checkout, whose working copy carries the uncommitted 4-line ledger fix for exactly that hash.
  Left untouched here to avoid duplicating/conflicting with that pending fix; with it, the full
  suite is green.
- `npm run build` (vite single-file): green (`dist/index.html 1,397.14 kB`). The rebuilt dist was
  restored afterwards and is **not** committed, following the L3043 precedent at HEAD (src commits
  land without `dist/index.html`; the landing rebuild owns it).

## Known boundaries (deliberate, fail-closed)

- A document string containing a lone-surrogate escape (accepted by JS `JSON.parse`, rejected by
  serde_json) fails closed as `entry_identity_invalid` / "not an object" instead of the more
  specific later defect. Unreachable from a real door's encoder; noted rather than hidden.
- `canonicalEntryIdentityMessage` formats `issued_at_ms` with JS `String(n)` in the shell before
  the wasm join (JS number formatting is a language semantic); for validated documents the Rust
  path formats the safe integer itself, byte-identical.

## Files

- `device/console-logic/{Cargo.toml,Cargo.lock,LOGIC_SOURCE.sha256,README.md,src/lib.rs}`
- `device/console/web/src/{logic.ts,entryIdentity.ts,entryIdentityWasm.test.ts}`
- `device/console/web/src/wasm/console_logic{,_bg}.{js,d.ts,wasm}` + `console_logic_bg.ts` (generated)
- this report

verdict:DONE
