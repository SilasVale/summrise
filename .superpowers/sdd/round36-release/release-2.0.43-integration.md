# R10-433 / task-684 — 2.0.43 linear integration branch

## Status

- Worktree: `/home/zss/summrise-product/.superpowers/worktrees/release-2.0.43-integration`
- Branch ref: **`integrate/2.0.43-linear`** (new branch, created locally only)
- Baseline: **`d82620c56008685b73284d7202e7cd20bfa8bb39`** (`origin/main`, the stated current main).
- Entry point: the already-linear approved chain at `90700dc3` (`fix/landing-touch-floor`), whose
  ancestry is `d82620c5 → 94b1b6df → 4ccfdc63 → 4cca533b → 1742ac67 → 1e04072f → 4135922c →
  eb42c2fa → 90700dc3`; those eight commits are preserved byte-for-byte (same SHAs).
- Method: `git worktree add -b integrate/2.0.43-linear … 90700dc3`, then `git cherry-pick` in
  dependency order for the two divergent lines (layout/S5/finalizer/verifier/device baseline and the
  four-commit console chain), then appended the two Activity-CLS commits. All candidate objects
  were verified with `git cat-file -e <sha>^{commit}` before use: `d82620c5`, `1e04072f`, `eb42c2fa`,
  `90700dc3`, `c901af6b`, `5c371f6d`, `022d6ccd`, `9c2a692a`, `e6052e24`, `0efafdad`, `bb713362`,
  `a7d78c62`, `46fb92cc` — all OK.
- Activity-CLS route: **direct cherry-pick of `a7d78c62` + `46fb92cc`**, no local rebuild. The console
  subtree at the mapped chain tail `41426447` was byte-identical to `0efafdad`
  (`git diff --quiet 0efafdad 41426447 -- device/console/web/` empty; dist blob
  `1eb961899618ab31814de24d428d3ab8d6c4641d` in both), so both patches applied cleanly; the tip's
  console subtree is identical to the chain lane's final `46fb92cc`, with rebuilt dist blob
  `1b6bfec1db6e5e09e22cbb4fee35587a031d0fdc`.
- **Pending:** rebase the whole sequence onto the new main once the panel-fix SHA is supplied by the
  lead (main will be `d82620c5` + panel fix). Do not push before that rebase.
- **No push, no tag, no product-code edits authored here.** Only semantic rebase conflict resolution
  and this document were written.

## Final SHA sequence (source → new)

| # | Source → new | Subject | Diff stat | Gate evidence |
|---|---|---|---|---|
| 1 | `94b1b6df803868cab0bcf67584eff3b5c71392c8` → same | docs: align first-run path and pack notes with 2.0.42 | 4 files, +100/−65 | docs-only; final `git diff --check` clean |
| 2 | `4ccfdc63264c28e55b46627bc91e7fc15df4eb90` → same | chore(device): delete unreferenced frame helpers and unused deps | 4 files, +28/−92 | Rust zero-ref cleanup; `cargo check --offline` rc=0 at final Rust tip |
| 3 | `4cca533b273f30b83870cd002bac58c2c653c827` → same | test(device): assert the pack delivery invariants | 2 files, +324 | pack assertions; `cargo check --offline` rc=0 (no full suite) |
| 4 | `1742ac675db9ae77fcec88d96ba8b7352398ac0c` → same | test(perf): gate CLS, long tasks and bundle budgets | 2 files, +685 | `node --check scripts/perf-gate.mjs`; `node --test scripts/perf-gate.test.mjs …` 11/11 at branch tip |
| 5 | `1e04072fd63424fa1d4833e8cf3a64eddfe2f7d7` → same | fix(landing): nav at mid widths, idempotent fingerprints | 29 files, +949/−608 | `node landing/check.mjs` rc=0; `node landing/fingerprint.mjs` ×2 → `10 assets, 0 renamed` |
| 6 | `4135922c1414a72594d97892a7b527794fafc9c9` → same | docs(release): draft 2.0.43 release notes | 1 file, +72 | docs-only |
| 7 | `eb42c2fa4252be0a4fb4eb4356d379f7cb247a2f` → same | docs: polish console host examples, label CDN redirect 2.0.43 | 2 files, +5/−3 | docs-only |
| 8 | `90700dc38b8e08c01162d0967b4b93e46310a951` → same | fix(landing): meet the 40px touch floor | 6 files, +274/−267 | landing check/fingerprint at tip rc=0 |
| 9 | `c901af6bb14c1ff66b4781461e9e5fa6f1a57467` → **`561a19ec8fd65d40dda9e4d158f2dc6328634a24`** | test(layout): drop false-positive assertions | 2 files, +204/−19 (includes ported harness) | `node --test scripts/layout-gate.test.mjs` **6/6 PASS**; resolution recorded in commit body |
| 10 | `9c2a692a866b1a9ab8422c817c46e559b966b89b` → **`aad8cb0f6b9a3844d78886499fdc0a17f1b4d266`** | docs: four-destination IA and S5 polish backlog | 1 file, +68 | new doc file only |
| 11 | `5c371f6daadd23af221597eccc2ffb09fdecdf7a` → **`3b46ded04766caa28f80b7f01e4e8bfe04441c50`** | fix(release): checked-in finalizer at proven 2.0.42 revision | 1 file, +126/−2 | `python3 scripts/test-finalize-release.py` **25 tests OK**; `finalize-release.py` blob identical to source (`f257ff50…`), no re-diff needed |
| 12 | `022d6ccdd2e0aeed41ea5f26df17da91a512411b` → **`c04766e83e4f327ca2d8f80cf0680895f8f8c3a8`** | test(release): read-only release acceptance verifier | 4 files, +1395 | `python3 -m py_compile scripts/verify-release.py` rc=0; self-test evidence 41/0 carried in commit |
| 13 | `e6052e241384472d2bee343810fa376340ea717f` → **`45a2e77b02a18f5173c337f9cd3557556aaee452`** | fix(device): baseline/previous from real current tree | 4 files, +410/−11 | `cd device && cargo check --offline` rc=0; full suite not run (IO-starved host) |
| 14 | `474b68b3745901f1bbd70c21ca0013ff64c479db` → **`667b654bd676f723a75e819ea938dd1c24e649ae`** | refactor(console): one source for fleet facts and actions | 21 files, +470/−245 | chain lane `npm test` 2040/2040 serial; no re-run here (too heavy) |
| 15 | `dd469d3ced5f7575607aa4539c787ffeeaf05d3e` → **`3a782b246948f352866745e76c6c521189232431`** | perf(console): reserve dashboard space, stop scroll thrash | 4 files, +100/−50 | chain lane `gate:browser` PASS 284 steps, Home CLS 0.0086/0.0117, terminal long task 0 ms |
| 16 | `9ff6aa827d8c79d065732274eac046c1dbe593b1` → **`9f1475a94fd17bb0529b5bca8ede3f87f0c2492c`** | test(console): read fleet summary, not removed verdict sentence | 1 file, +23/−9 | `node --check device/console/web/scripts/browser-gate.mjs` rc=0 here; chain lane 2040/2040 |
| 17 | `0efafdad19840049a82369b0d9b8084a1c3ddff6` → **`41426447c6ec291831ab1952f50d0377a39aed24`** | fix(console): one aria-current, 40px phone tap floor | 4 files, +16/−11 | chain lane: one visible aria-current, tap targets 40×40; local `node --check` only |
| 18 | `a7d78c62450b33a1f64ac51f5bd022ea96b5ad01` (cherry-pick of `bb713362`) → **`29f8b63d8d325702bd62970a99e52721ac75cf28`** | perf(console): reserve the activity layout | 3 files, +19/−1 (`HomePage.tsx`, `app.css`, `styles/activity.css`) | chain lane Activity-CLS evidence; clean cherry-pick, `node --check` gates unchanged |
| 19 | `46fb92ccdec6af6ca0b20b52ee2e7ce3b31033dd` → **`09aef00dab528f5c3f8aa8ac844b3b707d9f7db0`** | build(console): rebuild embedded page for activity layout reserves | 1 file, +2/−2 (`dist/index.html`) | embedded dist blob `1b6bfec1db6e5e09e22cbb4fee35587a031d0fdc` matches chain lane; `git status` clean, no local rebuild |
| 20 | `e3a2938c1c042a07fae8428dec1c795c28af7016` → **`4ee1f7d972f167076e729861d823837ff49f7f71`** | fix(console): clear the remaining layout gate defects | 2 files, +57/−18 (`app.css`, `layoutContract.test.ts`) | clean cherry-pick (no conflict); both Activity reserves and the new 640–768px 44px touch floor / in-flow tabbar / percent skeleton widths verified present; lane evidence `console-layout-defects-fix.md`: 35→8 cells, npm test 2040/2040, typecheck/build, gate:browser 284 steps |
| 21 | locally built (no source SHA) → **`41af128773635e1627395a4cc03fd9f5f80a72cc`** | build(console): rebuild embedded page for layout defect fixes | 1 file, +1/−1 (`dist/index.html`) | `cd device/console/web && npm run build` rc=0 (167 modules, 6.09s, 1,253.88 kB / gzip 337.84 kB); `git status` clean afterwards |

This document was first committed as `b85d1a5ece9f9cde3506829ac453ead8bf1e6b0e` and is refreshed by
doc-only follow-up commits after rows 18–19 and 20–21; the reported branch tip is the latest one.

## Fast-forward relationship

- `git merge-base --is-ancestor d82620c5 HEAD` → **true**: the sequence fast-forwards over
  `d82620c5` / `origin/main`, so a single `git push` of this ref can advance main linearly once the
  panel lane's commit is reconciled by the lead.
- The local `main` ref still points at `936e9d01` (an ancestor of `d82620c5`, 113 commits behind);
  it was **not** moved. The panel-fix commit being prepared by the other lane is deliberately **not**
  in this branch.
- No push and no tag were performed.

## Semantic conflict resolutions (recorded in the respective commit bodies)

1. `c901af6b → 561a19ec` (`scripts/layout-gate.mjs`, `scripts/layout-gate.test.mjs`): the two lines
   had diverged gate designs. Kept the surviving newer gate (live surfaces, ops parity, bounded
   launch retry) and ported the source's single `visible()` rule into panes/clipped/spill/tall
   (closed `<details>`, zero-clip, opacity 0, off-screen fixed layers, `-Infinity` spill seed,
   `visible(child)`). The self-test file did not exist on this line: added the harness plus the
   width/h1 tests compatible with the surviving gate and all three new visibility tests; dropped
   three stale V/X/T fixtures belonging to the divergent variant. Final result 6/6 PASS.
2. `5c371f6d → 3b46ded0` (`scripts/test-finalize-release.py`): kept the richer authority-precheck
   and API-fallback self-tests already on this line, added the source's fixture counters and
   redirect-evidence markers, and appended the seven unique proven-revision cases (signature
   defaults, refusal paths, destination-exists, frozen adapter pin). Result 25/25 PASS.
   `scripts/finalize-release.py` was already byte-identical to the source revision, so the commit
   contributes no finalizer-code diff.
3. `e6052e24 → 45a2e77b` (`device/device/src/host.rs`): kept the newer `current_state` and its
   validated `pointer_version_name`, and ported `previous_state` / `version_channel` (from
   `previous.txt`) plus the store imports, wire-shape doc and TDD test. `update_state` now reports
   `current` from `current.txt` and `previous` from `previous.txt`; `pending` stays a baseline
   generation.

Every commit's diff paths were checked with `git diff-tree --name-only`: each stays inside its
intended scope (docs, scripts, landing, device, console web, or round-36 evidence). No unrelated
file was touched.

## Fast gates actually run at the final tree

| Command | Result |
|---|---|
| `node --check` on `scripts/perf-gate.mjs`, `scripts/layout-gate.mjs`, both `*.test.mjs`, `landing/check.mjs`, `landing/fingerprint.mjs`, `device/console/web/scripts/browser-gate.mjs` | 7/7 rc=0 |
| `NODE_PATH=/home/zss/summrise-product/device/console/web/node_modules node --test scripts/perf-gate.test.mjs scripts/layout-gate.test.mjs` | **11/11 PASS** (without `NODE_PATH` only the real-Chromium test fails: `playwright` missing in the fresh worktree — environmental, not a code defect) |
| `python3 scripts/test-finalize-release.py` | **Ran 25 tests … OK** |
| `python3 -m py_compile scripts/verify-release.py` | rc=0 |
| `node landing/check.mjs` | rc=0 — 112 strings / 2 languages, 37 ids, 28 contrast pairs |
| `node landing/fingerprint.mjs` (twice) | rc=0 both runs — `fingerprint: 10 assets, 0 renamed`, identical output |
| `git diff --check` and `git diff --cached --check` | rc=0 / rc=0 |
| `cd device && cargo check --offline` | rc=0 at the device-baseline commit (warnings only); no full suite |

Console unit tests (`npm test`, 2040/2040 serial) were **not re-run here** — the host is IO-starved
and the chain lane already recorded them; see `.superpowers/sdd/round36-release/console-chain-rebase.md`
in the main checkout (not committed in this branch) for the chain's own gate/typecheck/build/perf
evidence.

## Still missing / deliberately excluded

- **Panel fix `daecff78` + dead-code fix** — still pending from another lane; not merged, no rebase
  onto the new main yet. When the exact new main SHA is supplied, rebase the whole sequence onto it.
- **console-layout-fixer follow-up — now appended (placeholder closed):** `e3a2938c → 4ee1f7d9`
  (row 20) plus the locally rebuilt dist (row 21). If that lane emits any further commit, append it
  and update this table again.
- **Second batch / remaining device items** — not approved/pushed yet; not included.
- Originally listed as missing but now **included**: the console chain
  (`474b68b3 → … → 0efafdad`, including `dd469d3c`), the device baseline fix (`e6052e24`), the
  Activity-CLS fix (`bb713362`/`a7d78c62` + `46fb92cc`, rows 18–19), and the layout-cleanup fix
  (`e3a2938c` + rebuilt dist, rows 20–21). Evidence: `.superpowers/sdd/round36-release/console-layout-defects-fix.md`
  in the main checkout (35→8 cells; the 8 remaining are documented gate artifacts with no visual
  overlap; npm test 2040/2040, typecheck/build, gate:browser 284 steps).

## Fast checks after the console appends

- `git diff --check` / `git diff --check 83b9c3d1..HEAD` — rc=0.
- `node --check` on the JS gates and `device/console/web/scripts/browser-gate.mjs` — rc=0 (unchanged).
- Activity-CLS dist sanity (before the layout cleanup): dist blob `1b6bfec1db6e5e09e22cbb4fee35587a031d0fdc`
  matched `46fb92cc` exactly, so no local rebuild was needed for that pair.
- Layout cleanup: `cd device/console/web && npm run build` rc=0 (167 modules, 6.09s, 1,253.88 kB /
  gzip 337.84 kB); tracked `dist/index.html` committed; `git status` clean afterwards. The temporary
  `node_modules` symlink to the main checkout was removed after the build.
- Scope: `git diff 83b9c3d1..HEAD --stat` lists only `device/console/web/dist/index.html`,
  `device/console/web/src/app.css`, `device/console/web/src/layoutContract.test.ts`. Both CSS change
  sets are present: Activity reserves (`.activity-page .page-head > div:first-child{min-height:180px}`,
  `@media(min-width:1100px) .dashboard-grid .machine-work-slot{min-height:566px}`,
  `.filter-count{min-height:2.5rem}`) and layout fixes (`@media (min-width:640px) and (max-width:768px)`,
  `grid-template-areas:"header" "alerts" "main" "tabbar"`, percent-first skeleton widths).
- `npm test -- --maxWorkers=1` was **not re-run here** (IO-starved host); relied on the console chain
  lane's already-proven 109 files / 2040 tests serial PASS, plus the layout lane's 2040/2040,
  recorded in `console-chain-rebase.md` and `console-layout-defects-fix.md`.

## Expected device-side effect of the included baseline fix (for 2.0.43 release note / acceptance)

After deploy, `state.get` should report `baseline.path → versions\2.0.42\summrise-device.exe`,
`baseline.file → c6bef671…`, `baseline.matches → true`, and `update.previous.version → 2.0.41`;
the wire shape is unchanged. Details: `.superpowers/sdd/round36-release/device-baseline-field-fix.md`.
