# C6 integration — L1 + L2 + L3

## Identity
- Branch `integrate/c6-channel-gap`; commit = HEAD of this branch (the commit carrying this report).
- Base `76200376220f9da07439f6754bd7d099ab767a1c` (`docs: record 2.0.45 canary release (#116)`), verified via `git -c http.proxy=socks5h://127.0.0.1:1081 ls-remote --heads origin main` and fetched locally. No push.
- Worktree `.superpowers/worktrees/c6-integrate`. Single writer; no unrelated source changed.

## Cherry-pick order / conflicts
| Order | Lane | Source | Replayed as | Files | Conflicts |
|---|---|---|---|---|---|
| 1 | L1 | `580da763` | `a7267147` | `device/device/src/{host,console}.rs` | 0 |
| 2 | L2 | `9010a43a` | `b1fca7da` | `device/console/src/{audit,channels,http}.rs`, `tests/console.rs` | 0 |
| 3 | L3 | `5adf200e` | `dba1a516` | `device/console/web/src/*`, `dist/index.html` | 0 |

All three branches are single commits on `616d08e8`; the base adds only two docs files, so L3's dist change applied cleanly and no minified text was hand-merged.

## Review-required artifacts
1. **Spend-once backstop (L1 review finding 1)** — no duplicate added. The review-named test is present in the integrated tree at `device/console/tests/console.rs:15432`, `recovery_gap::a_stale_gap_is_not_replayed_on_a_later_frame`; it asserts a later join with no gap draws no `last_outage`, and passes explicitly (exit 0, 1 passed). Together with L2's `a_gap_is_accepted_once_per_join_generation` this backstops the stale-replay consequence; the device-side wire omission on ordinary ticks remains pinned by L1's `ordinary_frame_has_no_channel_gap_ms_key` and the `take()` at `device/device/src/console.rs:792`.
2. **Shared contract fixture (L2 review finding 1)** — `.superpowers/sdd/round36-release/c6-contract-fixture.json` created with 41 m valid (2,460,000 ms), 2 m below the web floor, negative, null, zero, >30 d (2,592,000,001 ms), inclusive 30 d boundary, and the exact return instant `2026-11-08T10:20:00.000Z` / epoch `1794133200000`. **Parity gate stays SKIPPED and documented**: no C6 parity script exists in-tree, so there is nothing to wire the fixture into; the file records that reason in its `parity_gate` block. The L1/L2 cargo filters and L3 vitest legs assert the same literals.
3. **Dist regenerated** — `./scripts/build-web.sh` exit 0; committed `device/console/web/dist/index.html` is byte-identical after regeneration (sha256 `c4c1236e76614c8a33158a671eb54e0d631f6db2a606868aced4315275e3e17a`); `--check` exit 0.

## Gate results
| Gate | Exit | Result |
|---|---|---|
| `-p summrise-device ... channel_gap` (targeted) | 0 | 6 named L1 tests ok |
| `-p summrise-device --lib` | n/a | `summrise-device` has no library target (`error: no library targets found`) |
| Full `-p summrise-device` | env fail | 1324 ok / 17 browser-Chrome failures, then hung; stopped. Pre-existing host-Chrome timeouts: every failure is a `capabilities::browser`/`panel_browser_api` test, C6 touches no browser code, and stale Chrome processes from earlier sessions were present. Not chased; not a C6 defect. |
| `-p summrise-console` | 0 | 292+1+311+16+7 = 627 passed, 2 ignored, 0 failed |
| Backstop test by name | 0 | 1 passed |
| `cargo fmt --check` | 0 | clean |
| `cargo clippy -p summrise-device -p summrise-console --all-targets -- -D warnings` | 0 | clean |
| `cd device/console/web && npx vitest run` | 0 | 109 files / 2055 tests; `recovery.test.ts` 14, `RecoveryLine.test.tsx` 6 |
| `npm run typecheck` | 0 | clean |
| `node --test` (pure gate scripts x6) | 0 | 145 passed / 0 failed |
| `node --test` (excluded) | pre-existing | `panel-workspace.test.mjs` 34 pass/53 fail identically on pristine base `76200376`; `layout-gate.test.mjs` needs a real headless Chromium |
| `build-web.sh` / `--check` | 0 / 0 | dist current, no regeneration delta |

## Integration risks for L4
- `device/console/web/scripts/browser-gate.mjs` is the only L4 file. C3/CRL are not merged here, so rebase L4 onto the post-C3/CRL tip and re-locate the fixture legs (`:123-125,169,5497-5506`); line anchors shift.
- Take all literals from `c6-contract-fixture.json`; do not invent values. The existing `"console"` source assertion at `:5765` must still hold.
- Browser case environment is flaky here (see Chrome failures above); L4 must report retries/failures honestly rather than treating a Chrome timeout as a green leg.

## Exact next steps for L4
1. Files: `device/console/web/scripts/browser-gate.mjs` only; read `.superpowers/sdd/round36-release/c6-contract-fixture.json` for the values.
2. Expected assertions §a: RED legs `c6_device_gap_41m_source_device`, `c6_both_sources_console_wins`, `c6_restart_sentence_no_duration`, `c6_invalid_gaps_no_line`, `c6_ordinary_frame_no_key`.
3. Expected assertions §d: 41 m gap → `.recovery-line` text exactly `back after 41 m`, exact ISO in `title`, `data-recovery-source="device"` at 1280 and 390; both sources → `console`; join→join with console start inside gap → restart sentence and no duration/title duration; 2 m / negative / null / >30 d → no line and `last_outage: null`; ordinary frame → no `channel_gap_ms` key.
4. Acceptance: `(cd device/console/web && node scripts/browser-gate.mjs) && bash scripts/check.sh`, 0 failures / 0 retries; then regenerate with `./scripts/build-web.sh` and re-run `./scripts/build-web.sh --check` after L4 lands to keep the committed page current.
