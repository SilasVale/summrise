# Rust化 Top5 第一步 — api/principal/terminal 认证簇测绘与首模块迁移

- Worktree: `/home/zss/wt-rust-api`, branch `feat/api-cluster-wasm`, from `main` @ `3cb5e17f`.
- Cargo target: `/home/zss/.cache/rust-api-target` (all cargo runs).
- Scope held: this task only, no subagents, no MCP/device calls, commit without push.
- Precedent followed: `rust-entry-identity.md` (and `rust-format-age.md`) — JSON-text seam in
  `logic.ts`, verbatim-oracle dual-run suite, native Rust tables, `build.sh` unmodified,
  public API of the migrated module unchanged, dist rebuilt and committed per this task.

## Cluster map (base `main` @ `3cb5e17f`; pure decision vs fetching/storage side effect)

### `device/console/web/src/api.ts` (1025 lines)

| Region | Lines | Pure decisions | Side effects / platform (stay TS) |
|---|---|---|---|
| Type declarations (`Session` … `WorkspaceView`, `AuditLine`) | 19–656 | none — compile-time JSON shapes mirroring the server | — (types cannot move to wasm) |
| `NoAnswer` | 668–683 | sentence: explicit `reason`, else status>0 template, else bare template | `Error` identity |
| `HttpError` | 685–696 | message fallback `message ?? code` | `Error` identity |
| `call<T>` | 698–739 | classification given (status, ok, text): JSON parse failure → `NoAnswer(path,status)`; `!ok` → `HttpError(status, error ?? statusText, message)`; principal-header attach gate `path !== MINT_PATH` | `fetch`, `credentialFor` await, 401 → `forgetPrincipal()`, body `JSON.parse` for the generic result |
| `requestBody` | 746–753 | pure parse: string → `JSON.parse` else raw string; non-string → `undefined` | throws are caught; `JSON.parse` is a platform parser |
| Mint orchestration `prepareAssertion` / `refreshIfStale` | 755–804 | gate reads (holder ready? assertion present? stale?) and the `mint_refused` sentence given the caught error's message | singleton in-flight promise, `ensureHolder`, the mint `call`, `acceptAssertion` state write |
| `api` object | 806–1023 | URL building (`encodeURIComponent`, `Math.trunc` — JS platform semantics); two inline classifications below | every route is a `fetch` through `call` |
| └ `auditExport` error/filename parse | 861–885 | `!ok` → code `error ?? statusText`, sentence `message`; filename regex `filename="([^"]+)"` with default `summrise-audit.ndjson` | `fetch`, `response.text()`, `headers.get` |
| └ `auditDay` counts guard | 897–905 | null / non-object / `client_calls` non-number → `NoAnswer("/audit/day", 0, "the day's answer carried no counts")` | the `call` itself |

### `device/console/web/src/principal.ts` (394 lines)

| Region | Lines | Pure decisions | Side effects / platform (stay TS) |
|---|---|---|---|
| Constants + types | 24–108 | none (types) | — |
| Module state | 114–122 | — | the storage: holder, assertion, its hash, page id, generation, pending promise — in-memory only, never persisted |
| Helpers | 126–153 | `refuse` constructor; `hex` encoding | `TextEncoder`, WebCrypto feature-detect, `getRandomValues` |
| `holderState` / `principalState` | 156–169 | pure projections of the state above | read-only |
| `assertionStale(now)` | 172–175 | pure: present && `now >= expires − ASSERTION_REFRESH_SKEW_MS` | `Date.now()` default (clock passed in by callers) |
| `forgetPrincipal` | 182–189 | — | state wipe + generation bump |
| `ensureHolder` / `rotateHolder` | 196–242 | generation-race refusal sentences given the race outcome | WebCrypto keygen/export, shared pending promise, state write |
| **Canonical trio** | **250–297** | **pure: `principalAssertionMessage`, `holderProofMessage`, `canonicalJson`** | — **MIGRATED here (below)** |
| `sha256Hex` / `assertionHashHex` | 299–308 | message composition (delegates to the trio) | WebCrypto digest |
| `pageTarget` | 315–318 | — | lazy random page id, state write |
| `acceptAssertion` | 324–338 | decision chain: holder not ready → `holder_mismatch`; holder mismatch → `holder_mismatch`; `now >= expires` → `assertion_expired` | stores assertion + async hash write |
| `credentialFor` | 344–388 | gate given (holder kind, assertion/hash presence, expiry vs now): refused / `none` / expired-refusal sentences | random nonce, page-target write, digest, Ed25519 sign, refusal-on-throw |
| `pagehide` listener | 392–394 | — | registration |

### `device/console/web/src/terminal.ts` (154 lines)

| Region | Lines | Pure decisions | Side effects / platform (stay TS) |
|---|---|---|---|
| `Grant` / `ToolDelivery` types | 12–15 | none | — |
| `ToolError` | 18–34 | default delivery: `fromDevice || 4xx → "answered"`, else `"outcome_unknown"` | `Error` identity (`instanceof` is load-bearing) |
| `toolFailure` | 37–48 | pure given (`instanceof ToolError`, `fromDevice`, `delivery`, message): the two prefixed sentences | `instanceof Error` message extraction |
| `PRE_SEND_CODES` + `consoleFailure` | 50–63 | pure sentence map; unknown code echoes the code itself | — |
| `notJson(text, status)` | 91–99 | pure: `<` page → edge sentence; one short line (≤80, trimmed) kept; else status sentence | — |
| `callTool` | 101–154 | classification given (status, parsed body): `isError` → device sentence verbatim; string `error` → delivery (`503 && delivery==="not_sent" && code ∈ PRE_SEND_CODES → "not_sent"`; 4xx → answered; else unknown) + `consoleFailure`; object `error` → numeric code / string-or-stringified message, `<500` answered; `!ok` → `` `${status} ${statusText}` `` | `fetch`, `response.text()`, `JSON.parse`, `structuredContent` passthrough onto `resultData` (must not be re-spelled by a JSON-text round trip without care) |

Platform conversions that are not decisions and stay in TS wherever they appear:
`instanceof`, `URL`/`encodeURIComponent`, JS `Date`/`Math.trunc` spellings at call sites,
`JSON.parse` placement for generic results, `fetch`/`response.text()`, WebCrypto, RNG,
the clock (callers pass `now`), and all module-state sequencing.

## What moved (this step: the smallest cohesive module)

The canonical trio — the exact bytes the workspace root signs and the holder signs/hashes —
is the smallest cohesive pure module in the cluster (~48 lines, one theme, zero I/O, typed
scalar/JSON inputs) and the one where a single wrong byte becomes a failed proof. Now Rust
in `device/console-logic/src/lib.rs` (fourth family, after formatting, entry identity and
format/age), mirroring the pre-migration TypeScript branch for branch:

| Decision | Wasm export | Was |
|---|---|---|
| Assertion canonical message (field order, `services` join, JS `String(number/bool)` spellings) | `principal_assertion_message_json` | `principalAssertionMessage` |
| Holder-proof canonical message | `principal_holder_proof_message_json` | `holderProofMessage` |
| Canonical JSON (key sort, array order, scalar/string escaping) | `principal_canonical_json` | `canonicalJson` |

Seam (entry-identity precedent): the shell `JSON.stringify`s its typed input and passes the
text across; Rust answers the string. `logic.ts` is the only place that knows the seam and
exports structural-copy types (`PrincipalAssertionClaimsData`, `PrincipalHolderProofData`)
because it must not import `principal.ts`, which imports it. `principal.ts` delegates with
one-line bodies; its public API (export names, types, signatures, refusal shapes) is
unchanged, and nothing else in the cluster was touched.

JS semantics spelled out in Rust rather than approximated:

- `String(number)` via the existing `js_number_string` (decimal `1e-6 <= |n| < 1e21`,
  exponential `1e+21`/`1.5e-7` outside) behind the numbered fields and canonical-JSON
  numbers — so `1e21` canonicalizes to `1e+21` exactly as `JSON.stringify` spelled it.
- Canonical-JSON key order is JS default `sort` = UTF-16 code-unit order, **not** Unicode
  scalar order: an astral key (high surrogate U+D83D) sorts before U+E000. Rust sorts the
  keys by their `encode_utf16()` units explicitly.
- String escaping is `JSON.stringify`'s (quote/backslash, `\b\f\n\r\t`, `\u00xx` controls,
  everything else raw) via serde_json's string writer — identical for every scalar a Rust
  `String` can hold.
- Untyped edges of the joins mirror JS: a field read through the array join spells
  missing/null empty; a field read through `String(...)` spells them `undefined`/`null`;
  `services` missing/null spells the empty line; a null service element spells empty
  between commas. Pinned by cases in both test suites.

## What stayed in TS (side-effect shell, unchanged)

`principal.ts`: all module state and its sequencing (`holder`/`assertion`/`assertionHash`/
`pageId`/`generation`/`pendingHolder`), WebCrypto (feature-detect, keygen, export, sign,
SHA-256), RNG (`randomHex`, `pageTarget`), the clock reads inside `assertionStale` /
`acceptAssertion` / `credentialFor` bodies, the `pagehide` wipe, and every fetch the wider
cluster makes (`api.call`, the mint call, `terminal.callTool`). `api.ts` and `terminal.ts`
are byte-identical in this change.

## Follow-up migration order (proposed, each one commit-sized like this one)

1. **Done here:** principal canonical trio (signed/hashed bytes).
2. **`terminal.ts` delivery classification** — `consoleFailure`, `notJson`, `toolFailure`'s
   sentence decision, `ToolError`'s default delivery, and `callTool`'s string/object-error
   classification as one wasm decision over (status, parsed-body JSON text). Cohesive ("投递
   分类"), ~90 pure lines, already pinned by `terminal.test.ts` (17 cases, incl. "additive
   message never echoed"). Care needed: `structuredContent` passthrough — the shell should
   keep enough of the parsed body to hand `resultData` over unrespelled.
3. **`api.ts` answer classification in `call<T>`** — `NoAnswer` sentence, `HttpError`
   fallback, parse-failure → `NoAnswer`, `!ok` → code/message extraction, plus the
   `auditDay` counts guard and the `auditExport` error/filename parse, as one wasm decision
   over (path, status, ok, text). The shell keeps `fetch`, the 401 wipe, the principal
   header, the mint sequencing, and `JSON.parse` of the generic success body.
4. **`principal.ts` gating decisions** — `assertionStale` (given expires + now),
   `acceptAssertion`'s decision chain (given holder kind/public hex, envelope holder,
   expiry, now), and `credentialFor`'s gate (given holder kind, assertion presence/hash,
   expiry, now) → refusal/`none`/proceed. Shell keeps state writes, hash, sign, random.
5. **Last / likely never:** `prepareAssertion`/`refreshIfStale` sequencing and
   `ensureHolder`'s pending-promise sharing are state machines over side effects; only the
   `mint_refused` sentence extraction is pure, and it is not worth a seam of its own.
   Types stay TS (compile-time), URL building stays shell (JS platform semantics).

## Wasm artifact — existing flow, reproduced

`device/console-logic/build.sh` ran unmodified. Environment notes, honestly (same as the
entry-identity and format/age precedents): `wasm-pack` is not on this box, so the local
shim at `/tmp/rust-entryid-tools/bin/wasm-pack` performed its two steps (cargo wasm32 build
+ the `wasm-bindgen` CLI 0.2.129 the crate pins); `wasm-opt -Oz` came from the same tools
(binaryen 132, `WASM_OPT=`); everything after that step is `build.sh` itself (glue patch,
base64 inline, freshness stamp).

- Output: `device/console/web/src/wasm/console_logic{,_bg}.{js,d.ts,wasm}` +
  `console_logic_bg.ts` regenerated; stamp `e11930788acab4135b95e5b6d8384f9246d51ee7ffc516a13778aa65e4edfe2f`.
- Size: wasm 132,581 B → 142,086 B (64,407 B gz). The growth is the recursive canonicalizer
  and JS-string helpers; serde_json was already in the module from entry identity, so no
  new dependency and no `Cargo.toml`/`Cargo.lock` change. Flagged as the cost of this port.
- Gates: `node scripts/check-console-logic.mjs` → `console-logic: ok — source e11930788aca…,
  wasm 142086 B, inlined 142086 B, glue patched`, exit 0. `scripts/build-web.sh --check`
  re-run after the commit (see the verification note appended below the commit; it rebuilds
  the page and diffs the committed dist).

## Equivalence tests

- Rust native (`cargo test --manifest-path device/console-logic/Cargo.toml`,
  `CARGO_TARGET_DIR=/home/zss/.cache/rust-api-target`): **29 passed** — 25 pre-existing +
  4 new (assertion message incl. services absent/empty and `1e21`/`2^53−1` spellings,
  proof message, canonical-JSON scalar/escape table, UTF-16 key-sort table).
  `cargo fmt --check` on the crate: clean.
- Existing TS suites unchanged and green through the wasm: `src/principal.test.ts`
  **11 passed** (its Ed25519 verification signs the wasm's holder-proof message and checks
  the canonical-JSON expectation), `src/api.test.ts` **40 passed**, `src/terminal.test.ts`
  **17 passed**, `src/entryIdentity.test.ts` **13 passed**,
  `src/entryIdentityWasm.test.ts` **102 passed**.
- New dual-run suite `src/principalWasm.test.ts` **42 passed**: the pre-migration pure
  logic copied verbatim as an oracle, candidate through `principal.ts`, same inputs over
  the tables above (6 claims, 4 proofs, 31 canonical values incl. `-0`, `1e21`, `1e-7`,
  `2^53−1`, escapes, numeric-like keys, astral-vs-U+E000 keys, undefined members,
  array `undefined`/`NaN`/`Infinity`, runtime-missing fields) asserting byte-equal outputs.
- `npx tsc --noEmit` in `device/console/web`: exit 0 (run with the repo `node_modules`
  linked in from the main checkout for local runs; the symlink is gitignored and was
  removed again afterwards).
- Full web vitest: **2634 passed, 1 failed**. The single failure is a timing assertion in
  `src/DeviceCard.test.tsx` ("keeps the machine's name in its own cell") — expected
  `seen 1[56]s ago`, received `seen 17s ago` under full-suite load (the test's own comment
  notes the fixture ages ~16 s before render). Isolated re-run: **34 passed**. This change
  does not touch `DeviceCard`, rendering or the age spelling.
- `npm run build` (vite single-file): green (`dist/index.html 1,472.19 kB`). The rebuilt
  dist **is committed with this change**, per this task's explicit dist requirement
  (following the format/age precedent at this base).

## Known boundaries (deliberate, fail-closed / documented)

- `canonicalJson`'s pinned domain is JSON values — its one production caller hashes a body
  `JSON.parse` produced. The seam stringifies first, so values JSON cannot spell behave as
  `JSON.stringify` spells them: top-level `undefined`/function/symbol cross as `"null"`
  (the pre-migration `?? "null"` fallback, kept); undefined object members drop in both
  spellings (kept); but a function/symbol-valued member (dropped by `JSON.stringify`,
  spelled `null` by the oracle), a `toJSON`-bearing object (honored by `JSON.stringify`,
  ignored by the oracle), circular values and BigInt (throw in both, with the platform's
  own error — TypeError from the seam vs the oracle's recursion/`JSON.stringify`) sit
  outside the pinned equivalence. No production input reaches any of these.
- Numbers beyond the JS safe range arrive already rounded by JS before the seam (the shell
  stringifies a JS number); the Rust side then spells that f64 with JS rules — byte-equal
  to what the oracle spelled from the same JS number.
- A JSON text containing a lone-surrogate escape (accepted by JS `JSON.parse`, rejected by
  serde_json) cannot be produced by the seam from a real JS string value except via a
  string that itself contains a lone surrogate; canonicalizing it fails closed to `"null"`
  instead of the oracle's `\udXXX`-escaped spelling. Unreachable from a parsed request
  body; noted rather than hidden (same boundary the entry-identity port records).

## Files

- `device/console-logic/{README.md,LOGIC_SOURCE.sha256,src/lib.rs}`
- `device/console/web/src/{logic.ts,principal.ts,principalWasm.test.ts}`
- `device/console/web/src/wasm/console_logic{,_bg}.{js,d.ts,wasm}` + `console_logic_bg.ts` (generated)
- `device/console/web/dist/index.html` (rebuilt page, committed per this task)
- this report

verdict:DONE
