# C6 contract parity gate — report

## Identity
- Branch `feat/c6-contract-parity`; commit = HEAD of this branch (the commit carrying this report).
- Base `699e6b54` (`integrate/c6-channel-gap`); worktree `.superpowers/worktrees/c6-parity`. Single writer; no push, no product behaviour change.

## What changed
- `scripts/check-c6-contract.mjs` — dependency-free gate reading the canonical fixture at `.superpowers/sdd/round36-release/c6-contract-fixture.json` (real path per `c6-l4-proposal.md:8`, not that doc's `device/console/web/scripts/` example).
- `scripts/check-c6-contract.test.mjs` — PASS fixture + one FAIL mutation per rule + CLI exit-code tests.
- Fixture `parity_gate` flipped `skipped`/`false` → `active`/`true` with `script`/`test` paths. **Fixture content added (needed for the requested rules):** `both_sources` (console 5 m + device 41 m → `away_ms` 300000, source `console`) and `restart_inside_gap` (sentence kept, `duration_shown: false`, restart instant inside the gap), per `c6-coverage-gap.md:31`.
- `README.md` beside the fixture documents both commands.

## Script CLI
```
node scripts/check-c6-contract.mjs [--fixture <path>]
node --test scripts/check-c6-contract.test.mjs
```
Exit 0 on PASS (`c6-contract: PASS — 25 rules, 9 cases, <path>`), 1 with `<path>: <message>` lines on a violation, 2 on unreadable/invalid fixture or bad args.

## Rules covered (25)
Identity 1–7: schema, wire key, 3-key outage set, source enum set, precedence, constant derivation, parity_gate self-check.
Return instant 8–10: epoch-ms number, ISO equals `new Date(epoch_ms).toISOString()`, exactMoment title contract.
Fixture 11–12: required both-sources/restart cases, inclusive-30d and over-max boundaries both pinned.
Per case 13–25: gap present/absent/nested/fractional/negative/zero → top-level integer + acceptance flag; 1..=max u64; outage null when rejected / exactly 3 keys when accepted; `away_ms` = winning gap; `back_at_ms` integer epoch-ms, never ISO; source enum; both-sources console precedence; web types; 5-minute floor; restart sentence with no duration, restart inside the gap.
## Mutation evidence
`node --test`: 41 tests, 41 pass, 0 fail. 38 mutations each produced the expected precise error path (ISO `back_at_ms` → `case valid_41m.last_outage.back_at_ms:`; `skipped` → `parity_gate.status:`). CLI mutation run exits 1; canonical exits 0.

## Gates (exit codes)
| Gate | Exit |
|---|---|
| `node --test scripts/check-c6-contract.test.mjs` | 0 (41/41) |
| `node scripts/check-c6-contract.mjs` | 0 |
| `node --check` both files | 0 / 0 |
| `bash scripts/build-web.sh --check` | 0 (dist SHA unchanged; deps linked from main worktree because fresh worktree had no `node_modules`) |

## Wiring choice
Not wired into `scripts/check.sh` or `ci.yml`: check.sh replays commands read from CI's `device` job, so a local-only step would diverge from CI and editing CI risks unrelated jobs. Commands documented in the README beside the fixture instead.

## Merge note
Merge/cherry-pick into `integrate/c6-channel-gap` (base `699e6b54`): five files, no source or dist change, no expected conflicts. The L4 browser gate keeps reading the fixture; the added case keys are additive.
