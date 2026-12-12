# Rust化 Top2 — format.ts & age.ts pure logic moved to Rust/wasm

- Worktree: `/home/zss/wt-rust-format-age`, branch `feat/format-age-wasm`, from `main` @ `5fd96f00`.
- Cargo target: `/home/zss/.cache/rust-format-age-target` (all cargo runs).
- Scope held: this task only, no subagents, no MCP/device calls, commit without push.
- Filenames as tasked, no discrepancy: `device/console/web/src/format.ts` and `.../age.ts` are the
  actual files. (Observed, untouched as out of scope: `auditTime.ts` carries its own local
  `grouped` copy; it is a different module's sentence, not `format.ts`'s.)

## What moved (pure decisions, now Rust in `device/console-logic/src/lib.rs`)

New `format_*` wasm exports, mirroring the pre-migration TypeScript branch for branch,
JS number/rounding semantics included:

| Decision | Wasm export | Was |
|---|---|---|
| Comma grouping (`String(n)` + `/\B(?=(\d{3})+(?!\d))/g`, quirks included) | `format_grouped` | `grouped` |
| Local `HH:MM` / `HH:MM:SS` | `format_clock_time` / `format_clock_time_seconds` | `clockTime` / `clockTimeSeconds` |
| Local ISO date (year unpadded) | `format_iso_date` | `isoDate` |
| Exact moment (local date+clock, UTC ISO with expanded year) | `format_exact_moment` | `exactMoment` |
| Coverage clause | `format_coverage_clause` | `coverageClause` |
| Day's calls sentence | `format_calls_line` | `callsLine` |
| Minutes-stating age | `format_seen_ago` | `seenAgo` |
| Newest-evidence pick | `format_last_heard_ms` | `lastHeardMs` |
| Reachability phrase | `format_presence_text` | `presenceText` |
| Fleet-prefix shortening | `format_short_device_name` | `shortDeviceName` |
| Duration spellings | `format_duration_age` / `format_compact_age` / `format_span_text` | `age` / `compactAge` / `spanText` (age.ts) |

JS semantics spelled out in Rust rather than approximated: `Math.round` (halves toward
+Infinity), `Math.max(0, NaN)` staying NaN, and JS `String(number)` (decimal for
`1e-6 <= |n| < 1e21`, exponential `1e+21`/`1.5e-7` outside, `Infinity`/`NaN` words) behind
the grouping regex and every numeric interpolation — so boundary inputs keep the old
spellings, including `grouped(12.3456) = "12.3,456"`, `grouped(0.000001) = "0.000,001"`,
`age(NaN) = "NaNd NaNh"`, `spanText(-90000) = "-90s"`, NaN clocks spelling `NaN:NaN`.

## What stayed in TS (side-effect/platform shell)

- `format.ts`: the `Date.now()` defaults of `seenAgo`/`presenceText`, and `message`
  (`instanceof Error` is a platform identity, not a decision). Public API unchanged: same
  exports, types (`DayCoverage`), signatures, and `shortId`/`age`/`ageAt` re-exports.
- `logic.ts` seam: JS `Date` local/UTC component extraction and the invalid-time
  `RangeError` `toISOString()` threw. Components, not `getTimezoneOffset()`: that offset
  truncates to whole minutes (measured: 1870 New York LMT reconstructs 2 s off), so local
  time is never rebuilt from an offset; the browser's own calendar conversion is the shell,
  exactly as `URL` parsing stayed shell-side for entry identity. `age.ts` forwards its three
  spellings; its `age` remains distinct from format.ts's fleet `age` re-export.

## Wasm artifact — existing flow, reproduced

`device/console-logic/build.sh` ran unmodified via the same local shim as the entry-identity
precedent (`/tmp/rust-entryid-tools/bin/wasm-pack`: cargo wasm32 build + wasm-bindgen CLI
0.2.129, then build.sh's own `wasm-opt -Oz` via `WASM_OPT=` from the same binaryen tools,
glue patch, base64 inline, freshness stamp).

- Output: `device/console/web/src/wasm/console_logic{,_bg}.{js,d.ts,wasm}` +
  `console_logic_bg.ts` regenerated; stamp `f2b41b7ee0c551a73d15b6f2905dd514716772f411f9b621b724370708f4f7ad`.
- Size: wasm 87,386 B → 132,581 B (60,855 B gz). The growth is the float-formatting and
  Unicode alphanumeric tables behind `js_number_string` and the `shortDeviceName` separator
  test; kept deliberately for JS parity, flagged here as the known cost of this port (the
  preceding port flagged its serde_json growth the same way).
- Gates: `node scripts/check-console-logic.mjs` → `ok — wasm 132581 B, inlined 132581 B`;
  xtask equivalent green, both exit 0.
- `device/console/web/dist/index.html` rebuilt and **committed with this change** (this task
  explicitly requires it, where the entry-identity commit left dist to the landing rebuild);
  `scripts/build-web.sh --check` re-run after the commit is green (see below).

## Equivalence tests

- Rust native (`cargo test --manifest-path device/console-logic/Cargo.toml`, target above):
  **25 passed** — 13 pre-existing + 12 new covering the grouping regex table and JS number
  thresholds, clock/date padding and NaN spellings, ISO expanded years, coverage/calls
  omissions, seenAgo boundaries, last-heard precedence (`0` is a moment), presence casing,
  shortDeviceName (separator/inside-word/Unicode), and the three duration scales with
  negative/NaN/Infinity inputs. `cargo fmt --check` on the crate is clean (the touched file
  carried pre-existing drift; formatting it is part of this diff).
- Existing TS suites unchanged and green through the wasm: `src/format.test.ts` **25 passed**,
  `src/age.test.ts` **10 passed**.
- New dual-run suite `src/formatAgeWasm.test.ts` **17 passed**: the pre-migration pure logic
  copied verbatim as oracle, candidate through `format.ts`/`age.ts`, same tables (grouping
  extremes, local instants incl. years 0/5/999/−1/10000 and fractional ms, coverage/calls
  combos, seenAgo rounding boundaries, presence/last-heard precedence, shortDeviceName
  fleet/Unicode cases, duration boundaries and non-finite inputs) asserting equal outputs.
  Also green under `TZ=America/New_York`, `TZ=Asia/Shanghai`, `TZ=Pacific/Chatham`, since
  the timezone conversion stays in the JS Date the oracle reads too.
- `npx tsc --noEmit` in `device/console/web`: exit 0 (repo `node_modules` linked in from the
  main checkout for local runs; removed again afterwards).
- Full web vitest: **2593 passed, 144 files** (includes the previously failing
  `App.legacy.test.ts`, green at this base). `npm run build`: green (`dist/index.html
  1,459.34 kB`).

## Known boundaries (deliberate, noted rather than hidden)

- `shortDeviceName` walks chars where JS indexes UTF-16 code units: identical unless the
  common prefix would split a surrogate pair (a Rust `String` cannot hold that lone
  surrogate — the same boundary `short_id` documents). The separator test uses Rust
  `char::is_alphanumeric` where JS used `/[\p{L}\p{N}]$/u`; these differ for
  Other_Alphabetic marks (e.g. dependent vowel signs) ending a shared prefix. Device names
  in the fleet are ASCII; no product input reaches either edge.
- `exactMoment` on an invalid time throws `RangeError("Invalid time value")` from the seam
  shell instead of from `toISOString()` — same type and message V8 produced; the throw
  point moved, the behavior did not.

## Files

- `device/console-logic/{README.md,LOGIC_SOURCE.sha256,src/lib.rs}`
- `device/console/web/src/{logic.ts,format.ts,age.ts,formatAgeWasm.test.ts}`
- `device/console/web/src/wasm/console_logic{,_bg}.{js,d.ts,wasm}` + `console_logic_bg.ts` (generated)
- `device/console/web/dist/index.html` (rebuilt page, committed per this task)
- this report

verdict:DONE
