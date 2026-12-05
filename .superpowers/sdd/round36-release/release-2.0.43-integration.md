# R10-433 / R11-001 — 2.0.43 linear integration branch

## Status

- Worktree: `/home/zss/summrise-product/.superpowers/worktrees/release-2.0.43-integration`
- Branch ref: **`integrate/2.0.43-linear`** (local only; no push, no tag)
- **New base / current main: `1c95093822ae7e5f6656104e81085e875553ee41`** — verified with
  `git cat-file -e` and `git rev-parse origin/main` (both match). Main advanced from `d82620c5` by
  three commits: `daecff78` (panel fix: `panel.rs`, `http.rs`, `panel-workspace.js`, a11y scripts),
  `d68abead` (dead-code cleanup), `1c950938` (legacy Activity page test migration).
- Rebase performed with **`git rebase --onto 1c95093822ae7e5f6656104e81085e875553ee41 d82620c5`**
  in the integration worktree: all **24 commits** replayed, linear, **zero conflicts**. The path
  sets are disjoint: `git diff --name-only d82620c5 1c950938` ∩ `git diff --name-only d82620c5
  940e3a99` = empty (main touched `device/device/src/{activity,http,panel}.rs`,
  `device/device/assets/panel-workspace.js`, `scripts/device-ui-a11y*`; the branch touched
  docs, landing, scripts gates, device baseline/pack files and `device/console/web/**`).
- Assembly history before the rebase: `git worktree add -b integrate/2.0.43-linear … 90700dc3`,
  then cherry-picks in dependency order (layout/S5/finalizer/verifier/device baseline, console
  chain, Activity-CLS pair, console layout cleanup + rebuilt dist) and three doc-only commits.
  Candidate objects were pre-verified with `git cat-file -e <sha>^{commit}` (all OK).
- Activity-CLS route: direct cherry-pick of `a7d78c62` + `46fb92cc` (no local rebuild) because the
  console subtree at the mapped chain tail was byte-identical to `0efafdad`. Console layout cleanup
  `e3a2938c` was also a clean cherry-pick; its dist was rebuilt locally and committed.
- **No product-code edits authored here**, only pre-approved commits, semantic conflict resolutions
  during the original assembly (preserved in the rebased commit bodies), and this document.

## Final SHA sequence (source → pre-rebase → post-rebase)

| # | Source → pre-rebase → final SHA | Subject | Diff stat | Gate evidence |
|---|---|---|---|---|
| 1 | `94b1b6df803868cab0bcf67584eff3b5c71392c8` → same → `b01d718ca53ea1ec83ec00d607dbf13d10838c11` | docs: align first-run path and pack notes with 2.0.42 | 4 files, +100/−65 | docs-only; `git diff --check` clean |
| 2 | `4ccfdc63264c28e55b46627bc91e7fc15df4eb90` → same → `8d4c25ba86a233edebc2c9cdd49265ee938426fe` | chore(device): delete unreferenced frame helpers and unused deps | 4 files, +28/−92 | `cargo check --offline` rc=0 on rebased tree |
| 3 | `4cca533b273f30b83870cd002bac58c2c653c827` → same → `324c62677f924d72335eb11b0d0ae2440da98347` | test(device): assert the pack delivery invariants | 2 files, +324 | `cargo check --offline` rc=0 (no full suite) |
| 4 | `1742ac675db9ae77fcec88d96ba8b7352398ac0c` → same → `2dcad32f3554b8d3e6a776c27a2da86506d9194e` | test(perf): gate CLS, long tasks and bundle budgets | 2 files, +685 | `node --check scripts/perf-gate.mjs`; `node --test …` 11/11 at rebased tip |
| 5 | `1e04072fd63424fa1d4833e8cf3a64eddfe2f7d7` → same → `5a20ce82686ec6b52b8628a28f940b4c04d0a202` | fix(landing): nav at mid widths, idempotent fingerprints | 29 files, +949/−608 | `node landing/check.mjs` rc=0; fingerprint ×2 `10 assets, 0 renamed` |
| 6 | `4135922c1414a72594d97892a7b527794fafc9c9` → same → `0ec8675711f85c8e932d5dac238db9a63d2dafd6` | docs(release): draft 2.0.43 release notes | 1 file, +72 | docs-only |
| 7 | `eb42c2fa4252be0a4fb4eb4356d379f7cb247a2f` → same → `4daa75c8e71918ab22c0a5f29b3609d7db0d3f01` | docs: polish console host examples, label CDN redirect 2.0.43 | 2 files, +5/−3 | docs-only |
| 8 | `90700dc38b8e08c01162d0967b4b93e46310a951` → same → `6f3fc8e23ee755a56510deba8032657027b2f79c` | fix(landing): meet the 40px touch floor | 6 files, +274/−267 | landing check/fingerprint at rebased tip rc=0 |
| 9 | `c901af6bb14c1ff66b4781461e9e5fa6f1a57467` → `561a19ec8fd65d40dda9e4d158f2dc6328634a24` → `1dfd83889dd9e1d25056a9a2eeb3691292f50c89` | test(layout): drop false-positive assertions | 2 files, +204/−19 | layout self-tests 6/6 PASS; resolution in commit body |
| 10 | `9c2a692a866b1a9ab8422c817c46e559b966b89b` → `aad8cb0f6b9a3844d78886499fdc0a17f1b4d266` → `c0f3db7b4dfb96eb1613c06b7e55d4aaaaaa48c6` | docs: four-destination IA and S5 polish backlog | 1 file, +68 | new doc file only |
| 11 | `5c371f6daadd23af221597eccc2ffb09fdecdf7a` → `3b46ded04766caa28f80b7f01e4e8bfe04441c50` → `9972eeb45a51c3b689316b51ceaeb0a96d71c8ec` | fix(release): finalizer at proven 2.0.42 revision | 1 file, +126/−2 | `python3 scripts/test-finalize-release.py` 25 tests OK |
| 12 | `022d6ccdd2e0aeed41ea5f26df17da91a512411b` → `c04766e83e4f327ca2d8f80cf0680895f8f8c3a8` → `a2c79234945b1fdad52db32b8d7ff5c34b2a9644` | test(release): read-only acceptance verifier | 4 files, +1395 | `python3 -m py_compile scripts/verify-release.py` rc=0; self-test 41/0 evidence in commit |
| 13 | `e6052e241384472d2bee343810fa376340ea717f` → `45a2e77b02a18f5173c337f9cd3557556aaee452` → `8026371724dba4bc8748d280590ec56f0f0d81d0` | fix(device): baseline/previous from real current tree | 4 files, +410/−11 | `cargo check --offline` rc=0 on rebased tree; resolution in commit body |
| 14 | `474b68b3745901f1bbd70c21ca0013ff64c479db` → `667b654bd676f723a75e819ea938dd1c24e649ae` → `011d6c8a3fd08d50365f6c5b91634057ac869dd8` | refactor(console): one source for fleet facts and actions | 21 files, +470/−245 | chain lane `npm test` 2040/2040 serial; not re-run here |
| 15 | `dd469d3ced5f7575607aa4539c787ffeeaf05d3e` → `3a782b246948f352866745e76c6c521189232431` → `ed64900e944882a9226b62b83b8be0bbb27b0b21` | perf(console): reserve dashboard space, stop scroll thrash | 4 files, +100/−50 | chain lane `gate:browser` 284 steps, Home CLS 0.0086/0.0117, long task 0 ms |
| 16 | `9ff6aa827d8c79d065732274eac046c1dbe593b1` → `9f1475a94fd17bb0529b5bca8ede3f87f0c2492c` → `7c589130c1bd21e753e506cce6122268b256aa71` | test(console): read fleet summary, not removed verdict sentence | 1 file, +23/−9 | `node --check device/console/web/scripts/browser-gate.mjs` rc=0; chain 2040/2040 |
| 17 | `0efafdad19840049a82369b0d9b8084a1c3ddff6` → `41426447c6ec291831ab1952f50d0377a39aed24` → `43e05a14c37fccd79fc17a7e72ab45e9cfa764c9` | fix(console): one aria-current, 40px phone tap floor | 4 files, +16/−11 | chain lane: one visible aria-current, 40×40 targets |
| 18 | `a7d78c62450b33a1f64ac51f5bd022ea96b5ad01` (of `bb713362`) → `29f8b63d8d325702bd62970a99e52721ac75cf28` → `ef43a689797fad720341c41fe0c99b380771232b` | perf(console): reserve the activity layout | 3 files, +19/−1 | Activity-CLS lane evidence; clean cherry-pick |
| 19 | `46fb92ccdec6af6ca0b20b52ee2e7ce3b31033dd` → `09aef00dab528f5c3f8aa8ac844b3b707d9f7db0` → `86ebfc9f3b17da9dfadb356a75950a782e3070b3` | build(console): rebuild embedded page for activity reserves | 1 file, +2/−2 | dist blob `1b6bfec1db6e5e09e22cbb4fee35587a031d0fdc` matched chain lane |
| 20 | `e3a2938c1c042a07fae8428dec1c795c28af7016` → `4ee1f7d972f167076e729861d823837ff49f7f71` → `bd17ab2b8a4a6c68020f28553fe9fa228052a9a8` | fix(console): clear the remaining layout gate defects | 2 files, +57/−18 | clean cherry-pick; both Activity reserves and 640–768px 44px floor / in-flow tabbar / percent skeletons present; lane evidence 35→8 cells, 2040/2040, 284 steps |
| 21 | locally built → `41af128773635e1627395a4cc03fd9f5f80a72cc` → `e64cf730a4779823da4dde8928901bbbdb6169d0` | build(console): rebuild embedded page for layout fixes | 1 file, +1/−1 | `npm run build` rc=0 (167 modules); final dist blob `a1f413ba696c2160ea817691ea7f74ada69d0ce1` |
| — | doc commits `b85d1a5e…`, `83b9c3d1…`, `940e3a99…` → `a46a3e0f1b6523d65f989c1fbb584ca6b330ba2e`, `25eb7899c88dc0554e4c6c497336efff726cff80`, `21390b7523d8cddf20b55b3860f37636cb90df2f` | docs(release): integration record (three updates) | docs/evidence only | tree clean after rebase |

The final commit ids above are the post-rebase sequence; this document's rebase update is the next
doc-only commit and its SHA is the reported branch tip.

## Fast-forward relationship

- `git merge-base --is-ancestor 1c95093822ae7e5f6656104e81085e875553ee41 HEAD` → **true**: the
  branch fast-forwards over the new main. A single push can advance `origin/main` linearly.
- Main's panel fix (`daecff78`), dead-code cleanup (`d68abead`) and Activity test migration
  (`1c950938`) are now **bases**, not duplicated commits; none was re-authored here.
- **No push was performed.** The lead will push once the CI run on `1c950938` is green.

## Semantic conflict resolutions (original assembly; preserved verbatim by the rebase)

1. `c901af6b → 561a19ec` (`scripts/layout-gate.mjs`, `.test.mjs`): kept the newer gate (live
   surfaces, ops parity, bounded launch retry) and ported the single `visible()` rule into
   panes/clipped/spill/tall; kept the compatible width/h1 and all three new visibility tests,
   dropped three stale V/X/T fixtures from the divergent variant. 6/6 PASS.
2. `5c371f6d → 3b46ded0` (`scripts/test-finalize-release.py`): kept the richer precheck/fallback
   suite, added the source's fixture counters, source markers and seven unique proven-revision
   cases. 25/25 PASS; `finalize-release.py` was already byte-identical to the source.
3. `e6052e24 → 45a2e77b` (`device/device/src/host.rs`): kept `current_state` and
   `pointer_version_name`, ported `previous_state`/`version_channel` and the TDD test.

The rebase onto `1c950938` had **no conflicts**; `git diff --name-only` was checked per commit and
each stays in scope (docs, scripts, landing, device, console web, round-36 evidence).

## Fast gates re-run on the rebased tree

| Command | Result |
|---|---|
| `git diff --check 1c950938 HEAD` | rc=0 |
| `node --check` × 7 (perf/layout gates + tests, landing check/fingerprint, console browser gate) | 7/7 rc=0 |
| `NODE_PATH=/home/zss/summrise-product/device/console/web/node_modules node --test scripts/perf-gate.test.mjs scripts/layout-gate.test.mjs` | **11/11 PASS** (NODE_PATH supplies `playwright`, absent in a fresh worktree) |
| `python3 scripts/test-finalize-release.py` | **Ran 25 tests … OK** |
| `python3 -m py_compile scripts/verify-release.py` | rc=0 |
| `node landing/check.mjs` | rc=0 — 112 strings / 2 languages, 37 ids, 28 contrast pairs |
| `node landing/fingerprint.mjs` ×2 | rc=0 both — `10 assets, 0 renamed`, identical output |
| `cd device && cargo check --offline` | rc=0 (all device/console crates; no full suite) |
| `git status` / console dist | clean; dist blob `a1f413ba696c2160ea817691ea7f74ada69d0ce1` identical to pre-rebase tip `41af1287` |

Console `npm test` (2040/2040 serial) was not re-run here (IO-starved host); the chain and layout
lanes' passes are recorded in `console-chain-rebase.md` and `console-layout-defects-fix.md`.

## Still missing / deliberately excluded

- **Second batch / remaining device items** — not approved/pushed yet; not included.
- **CI on `1c950938` still in progress** — push deferred to the lead until green.
- Included already: panel fix (now in base `1c950938`), console chain incl. `dd469d3c`, device
  baseline fix `e6052e24`, Activity CLS (`bb713362`/`a7d78c62` + `46fb92cc`), console layout cleanup
  (`e3a2938c` + rebuilt dist).

## Expected device-side effect of the included baseline fix (2.0.43 release note / acceptance)

After deploy, `state.get` should report `baseline.path → versions\2.0.42\summrise-device.exe`,
`baseline.file → c6bef671…`, `baseline.matches → true`, and `update.previous.version → 2.0.41`;
the wire shape is unchanged. Details: `.superpowers/sdd/round36-release/device-baseline-field-fix.md`.
