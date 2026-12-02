# Integration readiness recheck — 12 APPROVED-but-unpushed branches (2026-12-02, round 32)

**Scope:** report + local scratch git simulation only. No push, no fetch, no merge into `main`, no
deploy, no canary, no device change, and — unlike the earlier report — **no `cargo`/`node` build or
test executed in this round**. All merges were attempted with `git merge --no-ff --no-commit` in a
throwaway worktree; successful merges were committed **only on the scratch branch**. No code
conflict was resolved and nothing was force-merged.

> ## OPERATOR-GATED — nothing merged / pushed / deployed
> `main` still points at `8a6092cf`. No branch was merged into `main`, no commit was pushed, no
> artifact was built or deployed, and the 7 failed merges were left as recorded object errors. This
> document is readiness evidence, **not** authorization. All runtime, device, canary and hosted
> acceptance steps remain operator-only (see §6).

---

## 1. Baseline facts

| Fact | Value |
|---|---|
| Repo / branch | `/home/zss/summrise-product`, `docs/goal-loop-recovery` |
| Branch HEAD at start | `3c32be0b1f4d10b26b30a239eb726c0bba16cca5` |
| `main` (untouched) | `8a6092cfbff379968ee644c306090ce41867778a` |
| Scratch worktree | `.superpowers/worktrees/integration-recheck` (kept for reviewer) |
| Scratch branch / start | `integration-recheck` @ `8a6092cf` (created once) |
| Scratch final HEAD | `b61c1cb83250a69936f22f4a9928184ff1003578` |
| Main worktree WIP | 11 modified + 17 untracked paths, unchanged before/after |
| Raw evidence | gitignored `.superpowers/sdd/round32-integration/` (see §8) |

The earlier report
[`2026-12-02-integration-readiness.md`](2026-12-02-integration-readiness.md) was written **before**
the 2026-12-01/02 object-loss incident and covered only five branches with clean `merge-base`
results. Rounds 29–31 repaired refs and trees; this recheck covers the full 12-branch approved set.

**Tree-read method correction.** `git ls-tree -r` alone lists entries but does not read blob bodies,
so it reported OK even for the two damaged branches. Readability here is proven with
`git cat-file --batch-check='%(objectname) %(objecttype)'` over every blob oid of each branch tip
(evidence: `tree-read.txt`, `blob-check.txt`).

## 2. Branch tips, tree-read status and ancestry evidence

All 14 branch refs match their expected tips. Twelve are fully readable; the two excluded branches
fail on the six known corrupt blobs.

| Branch | Tip | Tree entries | Blob bodies | `merge-base(main, branch)` / evidence |
|---|---|---|---|---|
| `feat/kiln-compile-plugin` | `f9864c14` | OK (745) | OK | **FAIL** corrupt commit `41194f1a285cd2b25825d2672d3c35935e671ed1` |
| `feat/kiln-v11` | `ca2e75a6` | OK (746) | OK | **FAIL** corrupt commit `41194f1a…` |
| `feat/panel-stage3` | `dff703b2` | OK (750) | OK | `8a6092cf` (clean) |
| `feat/panel-stage4` | `f81aeb1b` | OK (753) | OK | `8a6092cf` (clean) |
| `feat/helper-integration` | `ce3e3cf2` | OK (725) | OK | `8a6092cf` (clean) |
| `feat/console-trust` | `1eeb704d` | OK (711) | OK | `8a6092cf` (clean) |
| `feat/recoverable-runs` | `a7b383e1` | OK (752) | OK | `8a6092cf` (clean) |
| `feat/verifiable-receipts` | `381aae22` | OK (716) | OK | **FAIL** corrupt commit `349f294f68598a3d8c1f1702a807dadf96ded68b` |
| `feat/console-run-recovery` | `cd188f1b` | OK (759) | OK | **FAIL** corrupt commit `891ef542cec5bc3d5c0fdad1559d5bbe1f7ad6bc` |
| `feat/exit-durable-runs` | `204c5372` | OK (756) | OK | **FAIL** corrupt commit `3812aa32a93ed005153813bdb704534edcd39b61` |
| `feat/honest-journal-rows` | `ab60792e` | OK (753) | OK | **FAIL** corrupt commit `12a6a68cd0863bf54cd961e25b9169da9063ad9e` |
| `feat/restart-safe-runs` | `b17939b1` | OK (755) | OK | `8a6092cf` (clean) |
| `feat/client-run-limits` | `fa69f7f9` | OK (762) | **FAIL** (4 blobs) | excluded — see §7 |
| `feat/authorization-card` | `f23a967d` | OK (714) | **FAIL** (2 blobs) | excluded — see §7 |

**Ancestry that could be proven** (`mergebase-matrix.txt`, `ancestry.txt`):

- `f9864c14` is an ancestor of `ca2e75a6` (base = `f9864c14`) — V1 → V1.1 dependency confirmed.
- `a7b383e1` is an ancestor of `b17939b1` (base = `a7b383e1`) — restart-safe line contains
  recoverable-runs.
- `base(panel-stage3, panel-stage4) = 6176ce20`; `base(panel-stage3, recoverable-runs)` and
  `base(panel-stage3, restart-safe-runs)` are also `6176ce20`. Neither tip is an ancestor of the
  other, so the panel line and the run line are siblings that diverged at the stage-3 gate commit.
- All other pairs either have base `8a6092cf` or **fail** with one of the corrupt objects above.
  No base was inferred where the command failed.

A **newly observed** corrupt object, `1ab211f068640c09ddc07c27d0e2fbcac6fa739f`, appeared when
merging `feat/recoverable-runs` on top of the cumulative scratch tree. It is not in the five-object
set named in the task book and should be added to the repair list.

## 3. Merge simulation results

Order used (dependency-aware): kiln V1 → V1.1 → panel-stage3 → panel-stage4 → helper-integration →
console-trust → recoverable-runs → restart-safe-runs → verifiable-receipts → console-run-recovery →
exit-durable-runs → honest-journal-rows. On CLEAN the merge was committed on the scratch branch.
Full transcript: `merge-log.txt`; script: `merge-sim.sh`.

| # | Branch (tip) | Merge-base / evidence | Result | Files changed | Scratch commit |
|---|---|---|---|---|---|
| 1 | `kiln-compile-plugin` (`f9864c14`) | FAIL `41194f1a` | **FAILED** (object error, no MERGE_HEAD) | 0 | — |
| 2 | `kiln-v11` (`ca2e75a6`) | FAIL `41194f1a` | **FAILED** (object error, no MERGE_HEAD) | 0 | — |
| 3 | `panel-stage3` (`dff703b2`) | `8a6092cf` | **CLEAN** | 63 | `6685a423` |
| 4 | `panel-stage4` (`f81aeb1b`) | `6176ce20` with #3 | **CLEAN** | 15 | `9fdd1f8e` |
| 5 | `helper-integration` (`ce3e3cf2`) | `8a6092cf` | **CLEAN** | 28 | `163e6760` |
| 6 | `console-trust` (`1eeb704d`) | `8a6092cf` | **CLEAN** | 17 | `6adf7df6` |
| 7 | `recoverable-runs` (`a7b383e1`) | `8a6092cf` vs main; FAIL `1ab211f0` vs cumulative tree | **FAILED** (object error) | 0 | — |
| 8 | `restart-safe-runs` (`b17939b1`) | `a7b383e1` ancestor (unprovable vs cumulative tree) | **CLEAN** | 13 | `b61c1cb8` |
| 9 | `verifiable-receipts` (`381aae22`) | FAIL `349f294f` | **FAILED** (object error) | 0 | — |
| 10 | `console-run-recovery` (`cd188f1b`) | FAIL `891ef542` | **FAILED** (object error) | 0 | — |
| 11 | `exit-durable-runs` (`204c5372`) | FAIL `3812aa32` | **FAILED** (object error) | 0 | — |
| 12 | `honest-journal-rows` (`ab60792e`) | FAIL `12a6a68c` | **FAILED** (object error) | 0 | — |

**Count: 5 CLEAN, 0 CONFLICT, 7 FAILED.** Every FAILED attempt returned rc 128 with
`fatal: loose object … is corrupt`; recovery was `git merge --abort || git reset --hard HEAD`, and
the scratch tree was clean after each (no MERGE_HEAD was ever set on a failure).

Note on #8: because `a7b383e1` is an ancestor of `b17939b1`, the successful merge of restart-safe-runs
brings recoverable-runs' tree content with it. That does **not** repair the corrupt history object
`1ab211f0…`; it only means the *files* are present in the scratch tree.

### Conflict table

| Conflict class | Count | Conflicted files | Classification / action |
|---|---|---|---|
| Observed merge conflicts | **0** | none | none |
| Potential conflict sites (shared paths) | see §4 | `device/Cargo.lock`, semantic Rust sources | do not resolve by hand; see §4 |

## 4. Overlap analysis

Method: `git diff --name-only 8a6092cf...<branch>` where the merge-base resolves; for the six
branches with a corrupt base, a documented **two-dot fallback** `git diff --name-only 8a6092cf
<branch>` was used and marked as such (`overlap-method.txt`, `diff-method.txt`, per-branch lists in
`diffs/`). The fallback is a snapshot comparison, not a merge-base diff.

- Distinct paths across the 12 branches: **207**; paths touched by 2+ branches: **117**.
- Pair counts (`overlap-summary.txt`, full path lists in `overlap-pairs.txt`): large overlaps are
  **shared lineage**, not independent edits — panel-stage3 ↔ panel-stage4 = 63;
  recoverable-runs ↔ each run-line branch = 69; panel line ↔ run line = 63; kiln V1 ↔ V1.1 = 48.
  Small cross-line overlaps: `device/device/Cargo.toml` (1 file) between verifiable-receipts and
  each of the panel/run branches; `device/Cargo.lock` (1 file) among 9 branches.

### `device/Cargo.lock` handling

Touched by **9** branches: kiln-compile-plugin, kiln-v11, panel-stage3, panel-stage4,
recoverable-runs, restart-safe-runs, console-run-recovery, exit-durable-runs, honest-journal-rows.
Classification: **TRIVIAL (generated), with a semantic caveat**. Do not hand-edit it. On a real
integrated tree the operator should regenerate it from the merged `device/` workspace and confirm
no dependency version regressed; then re-run every gate in §6 because each gate was proven on its
own lock. Note that the historical kiln-v11 evidence asserted "no dependency/lockfile change" on
*its own* lock — an integrated regeneration is expected and must not be read as a regression.

### Semantic shared files

`device/device/src/main.rs`, `device/device/src/mcp.rs`,
`device/core/src/capabilities/runs.rs`, `device/device/Cargo.toml`,
`device/console/src/activity.rs`, and `scripts/check-activity-contract.mjs` are SEMANTIC by nature
and shared across the panel/run/console lines. In the scratch simulation Git auto-merged them
(e.g. the `restart-safe-runs` merge printed `Auto-merging device/device/src/main.rs` and
`device/device/src/mcp.rs`) with zero conflicts. Any future rebase rather than merge must preserve
the newest line's versions of these files; a human decision, not a mechanical resolution.

## 5. Recommended cumulative merge order (for the operator)

1. `feat/kiln-compile-plugin` → 2. `feat/kiln-v11` — **repair `41194f1a` first**; V1 must precede
   V1.1 (proven ancestor).
3. `feat/panel-stage3` → 4. `feat/panel-stage4` — stage3 before stage4 (shared base `6176ce20`).
5. `feat/helper-integration` → 6. `feat/console-trust` — independent; any position.
7. `feat/recoverable-runs` (after stage3, shared base `6176ce20`; **repair `1ab211f0` first**) →
   8. `feat/restart-safe-runs` — proven descendant of #7.
9. `feat/verifiable-receipts` → 10. `feat/console-run-recovery` → 11. `feat/exit-durable-runs` →
   12. `feat/honest-journal-rows` — ancestry unprovable due to corrupt commits; merge independently
   and fix each corrupt object (`349f294f`, `891ef542`, `3812aa32`, `12a6a68c`) first.

The order is a recommendation for a *repaired* object DB. In the current DB only steps 3–6 and 8 are
mergeable; steps 1, 2, 7 and 9–12 fail before any content merge.

## 6. Gate commands the operator must re-run on an integrated tree

**Not executed in this round.** Common guard: `PATH=/home/zss/.cargo/bin:$PATH`, `--offline -j 2`
where shown, zero `cargo`/`rustc` processes (`ps -eo comm | grep -cE '^(cargo|rustc)$'` = 0),
≥1200 MB free when the kiln gate runs, Node tests with `--test-concurrency=1`, and **never
`--release`**. Gates from the old report §5 are retained verbatim; the seven newer branches come
from their own whole-branch review notes.

| Branch | Gate commands to re-run (evidence source) |
|---|---|
| `kiln-compile-plugin` | `cargo test -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host`; `cargo fmt --check`; `cargo clippy … --all-targets -- -D warnings`; plugin-host suite + `device/kiln/tests/contract.rs` per canary-checklist (old report §5) |
| `kiln-v11` | 7 commands: three crate tests (`--offline -j 2`), `--test contract`, `--test artifacts`, `cargo fmt --all -- --check`, clippy, Windows GNU + MSVC `cargo check` (old report §5) |
| `panel-stage3` | `scripts/check.sh`; `node scripts/check-activity-contract.mjs && node --test --test-concurrency=1 scripts/*.test.mjs && (cd device/console/web && npm run typecheck && npm test)`; ignored `device_ui_browser_acceptance`; `render_panel_for_review` + `layout-gate.mjs` (old report §5) |
| `panel-stage4` | `scripts/check.sh`; same Node chain; ignored `device_ui_browser_acceptance`; `render_panel_for_review && CHROME=… node scripts/layout-gate.mjs … 390 1280 1440` (`2026-12-03-panel-stage-4.md`) |
| `helper-integration` | `scripts/check.sh`; `--test installer_upgrade`; fmt; clippy; `check-architecture.mjs`; `verify-linux-unit.sh` + `verify-macos-plist.sh`; electron `test` + typecheck; `cargo xwin check` + `cargo xwin build` for `summrise-helper`; `stage-helper-fixtures.mjs` (old report §5) |
| `console-trust` | console crate test, `--test console`, `--test workspace`, fmt, clippy, `check-console-logic.mjs`, web typecheck, web test, `gate:browser` (old report §5) |
| `recoverable-runs` | `scripts/check.sh`; Node contract chain + console typecheck/test; `cargo test -p summrise-core` + full device bin (`2026-12-04-recoverable-runs.md`) |
| `restart-safe-runs` | `scripts/check.sh` (quiet window); device bin; `--test runs_restart`; fmt; clippy; `check-activity-contract.mjs`; Node console suite (**gate I was NOT green under load — must be re-run**); manifest guard (`2026-12-06-restart-safe-runs.md`) |
| `verifiable-receipts` | core tests; device bin; bin `summrise-receipt`; `--test receipt_cli`, `receipt_wire`, `receipt_honesty`; fmt; clippy; `check-architecture.mjs` (device-bin gate had one transient Chromium flake; retry was green) (`2026-12-05-verifiable-receipts.md`) |
| `console-run-recovery` | web typecheck; web test; `gate:browser`; `-p summrise-console` tests; fmt; clippy; `check-console-logic.mjs`; `check-architecture.mjs` (`2026-12-08-console-run-recovery.md`) |
| `exit-durable-runs` | `scripts/check.sh`; device bin; `--test runs_exit`; fmt; clippy; `check-activity-contract.mjs`; `check-architecture.mjs`; **web typecheck was unexecuted on that branch — add it after integration** (`2026-12-11-exit-durable-runs.md`) |
| `honest-journal-rows` | device bin; `-p summrise-core`; fmt; clippy; `check-activity-contract.mjs`; `check-architecture.mjs`; web typecheck; `gate:browser` (`2026-12-07-honest-journal-rows.md`) |

Each gate was proven on its own tip/lock; none has been proven on a merged tree. Device acceptance,
canary, hosted deploy and Windows-native supervision remain unexecuted and operator-gated on every
branch.

## 7. Excluded branches — do not merge or attempt

| Branch | Tip | Missing blobs |
|---|---|---|
| `feat/client-run-limits` | `fa69f7f9` | 4: `RunForm.tsx` `5eafddec…`, `runHonesty.ts` `9f36547e…`, `RunForm.integration.test.tsx` `efcbe6bb…`, `device/src/mcp.rs` `388717b3…` |
| `feat/authorization-card` | `f23a967d` | 2: `device/console/web/src/api.ts` `e837e432…`, `authCard.ts` `ab6e909a…` |

All six fail `git cat-file -t` with `inflate: data stream error (unknown compression method)`;
no readable local copy exists (`blob-check.txt`). Their worktrees contain **older** file contents,
not the missing versions, so copying from a worktree would be dishonest. They must be restored from
a backup/another machine before any integration. They were not merged, pushed or repaired here.

## 8. Evidence index and residual risk

Evidence, all under gitignored `.superpowers/sdd/round32-integration/`:

- `branches.txt`, `tree-read.txt`, `blob-check.txt` — tips and readability proof.
- `mergebase-main.txt`, `ancestry.txt`, `mergebase-matrix.txt` — exact base results/failures.
- `merge-sim.sh`, `merge-log.txt` — raw merge transcript (**full log**).
- `overlap-method.txt`, `diff-method.txt`, `diffs/*.txt`, `overlap-pairs.txt`,
  `overlap-summary.txt` — per-branch diffs and pairwise intersections.
- `final-state.txt` — final heads and safety checks.

**Residual risks:**

1. **Corrupt history objects:** six named commit objects (`41194f1a`, `349f294f`, `891ef542`,
   `3812aa32`, `12a6a68c`, plus newly found `1ab211f0`) make `merge-base` and therefore `git merge`
   fail for 7 of 12 clean branches. `git fsck --full` remains broken from the data loss; no pack
   rewrite, repair or prune was attempted.
2. **6 unreadable blobs** in the two excluded branches (§7) — no local source of truth.
3. **All 12 branches are unpushed** local-only work; no remote copy exists as a backup.
4. **Cumulative tree is partial:** only 5 merges committed on the scratch branch; 7 branches are
   absent from it. A CLEAN result for an individually merged branch is not proof of a conflict-free
   all-12 integration — the corrupt bases prevent that test today.
5. **No verification executed this round** (host shared, no builds allowed); all §6 gates are
   re-run obligations on the integrated tree.
6. `device/Cargo.lock` will be regenerated on integration; semantic shared Rust files were
   auto-merged by Git in the scratch test but need human review on rebase.

**Safety statement:** scratch worktree/branch `integration-recheck` was kept (final HEAD
`b61c1cb8`). `main` remained at `8a6092cf`; the main worktree's pre-existing WIP was untouched; no
other agent's worktree was checked out or modified; nothing was pushed, deployed, force-merged, or
built. Merge/push/deploy remain operator-only actions.

---

## 9. Round-33 addendum: hash-proven ancestor repair (2026-12-02)

Five of the six corrupt ancestors were **reconstructed, not guessed**. Each candidate was accepted
only when `sha1("commit " + len(bytes) + "\0" + bytes)` equalled the lost id. Parent, committer time
and message came from the creation reflog line; the tree id came from an exhaustive search over all
27,672 locally known object ids; the cherry-pick's author time and full body came verbatim from its
readable source commit `b574570`. Full method, rejected variants and raw bytes:
`.superpowers/sdd/round33-ancestors/`.

| Object | Type | Verdict |
|---|---|---|
| `41194f1a…` | commit | **RECOVERED** `41194f1a285cd2b25825d2672d3c35935e671ed1` (532-byte cherry-pick, full body) |
| `349f294f…` | commit | **RECOVERED** `349f294f68598a3d8c1f1702a807dadf96ded68b` (322 bytes) |
| `891ef542…` | commit | **RECOVERED** `891ef542cec5bc3d5c0fdad1559d5bbe1f7ad6bc` (310 bytes) |
| `3812aa32…` | commit | **RECOVERED** `3812aa32a93ed005153813bdb704534edcd39b61` (307 bytes) |
| `12a6a68c…` | commit | **RECOVERED** `12a6a68cd0863bf54cd961e25b9169da9063ad9e` (311 bytes) |
| `1ab211f0…` | **tree** (`040000 device` in tree `769b1689…`) | **UNPROVEN** — loose file is 144 zero bytes; no readable duplicate, no pack copy, and no `write-tree` from any of the 42 worktrees' `device/` or `device/device/` matched. Original left in place; archived copy in `objects-quarantine/`. |

`git cat-file -t` now says `commit` for all five; `fsck --full` error lines fell from 1,896 to 1,233.

**Merge recheck:** new scratch branch/worktree `integration-recheck2` at `8a6092cf`; round-32
`integration-recheck` untouched. Seven previously blocked branches, in dependency order:

| Branch | Result | Detail |
|---|---|---|
| `feat/kiln-compile-plugin` | FAILED | corrupt `1b1983f8…` (out of scope) |
| `feat/kiln-v11` | FAILED | corrupt `1b1983f8…` (out of scope) |
| `feat/recoverable-runs` | **CLEAN** | 69 files, `c00800d3` |
| `feat/verifiable-receipts` | FAILED | corrupt `7ec0c640…` (out of scope) |
| `feat/console-run-recovery` | **CLEAN** | 23 files, `a2af9e6e` |
| `feat/exit-durable-runs` | FAILED | corrupt `805f4104…` (out of scope) |
| `feat/honest-journal-rows` | **CLEAN** | 4 files, `05028d40` |

CLEAN 3 / CONFLICT 0 / FAILED 4 (round 32: CLEAN 0 / FAILED 7 for these seven). `1ab211f0…` no
longer blocks: from base `8a6092cf` the recoverable-runs merge avoids its orphaned tree chain.

**Remaining blockers:** the tree `1ab211f0…`; three further corrupt ancestors (`1b1983f8…`,
`7ec0c640…`, `805f4104…`, outside the six-object scope); and four recovered commits whose own
root trees are corrupt (`f547e0cc…`, `abdfdab…`, `adf19ec…`, `829add17…`) — no worktree proof was
found for those trees, so they were not repaired. §7's six unreadable blobs are unchanged.

**Fallback (recorded, not implemented):** operator fetch from the canonical remote to replace the
remaining corrupt objects; if no remote copy exists, a tree-level synthetic integration from the
readable branch tips, explicitly labelled as not representing the lost intermediate history.
No conflict resolution, force operation, push or build was performed. `main` stayed at `8a6092cf`;
`git show-ref --heads` emitted zero bytes of stderr.

## 10. Round-34 addendum: one hash-proven ancestor repair, recheck and residual blockers (2026-12-02)

The same rule as §9 was applied: a commit candidate is accepted only when
`sha1("commit " + len(bytes) + "\0" + bytes)` equals the lost id, and a tree only when a fresh
`GIT_INDEX_FILE` `write-tree` reproduces it. No field was guessed; nothing was pushed, fetched,
merged into `main`, repacked, deployed or built. Evidence: `.superpowers/sdd/round34-ancestors/`.

| Object | Type | Verdict |
|---|---|---|
| `805f41042c7df3e4553d139d5dee3698e8a4690c` | commit | **RECOVERED**. Reflog `feat/exit-durable-runs`: `24a129ef… → 805f4104…`, `1796123209 +0000`, `commit: fix(runs): refuse wait:false when no worker can own the child`. Parent `24a129ef…` (readable); author = committer = `SilasVale <38638768+SilasVale@users.noreply.github.com> 1796123209 +0000`; tree `7344acc9fbd36b30a9c64c3b93df9dfa5f01cea3` found by exhaustive search over all 27,846 known object ids and verified as a `tree`. The 320-byte candidate is the **unique** SHA-1 match; corrupt original quarantined, object written with `git hash-object -w -t commit --stdin`, `git cat-file -t` = `commit`. Bytes/script: `commit-bytes-805f4104`, `reconstruct-805f4104.py`. |
| `1b1983f806834093edec4b1bf0c33d984aa6bec2` | commit | **UNPROVEN**. Reflog `feat/kiln-compile-plugin` line 46 gives parent `4bb3dc1b…`, committer time `1796058580` and subject `fix(kiln): bound build logs and redact configured env values (I4, sec-I5)`; it is a cherry-pick of `c0aa8e61…` (identified from `fix/kiln-harden-logs`' reflog/worktree HEAD, created `1796057498`). That source commit is **itself corrupt** (394 zero bytes), so the full message body and author line are unavailable. A subject-only candidate brute-forced over all 27,846 object ids (author times `1796057498` and `1796058580`) yielded **0** SHA-1 matches. Missing: root tree id and full message body/author line. Left corrupt in place. |
| `7ec0c640b78dc52b2dc9d2d310af36c505e15ca7` | unknown | **UNPROVEN**. All 281 `.git` reflog files searched: zero hits as old or new target. No loose or packed object references the oid, so its type cannot be inferred; loose bytes are 84 zeros and zlib salvage fails. No reflog metadata, no parent/tree, no message — nothing hash-checkable. |
| `f547e0cc…`, `abdfdab…`, `adf19ec…`, `829add17…` (full ids in `commit-verdicts.txt`) | tree | **UNPROVEN**. Root trees of the four round-33 recovered commits. Fresh-index `write-tree` over all **46** worktree indexes matched none; no readable copy in 8 `/home/zss/wt` clones or 7 pack indexes; loose bytes are 474/474/475/474 zeros (salvage impossible). These are ancestor commits, so no worktree is checked out at them and descendant indexes differ — local material cannot prove their bytes. Archival copies quarantined; originals left in place. |

**Merge recheck:** new scratch worktree/branch `integration-recheck3` at `8a6092cf`; round-32
`integration-recheck` and round-33 `integration-recheck2` untouched. Same dependency order:

| Branch | Result | Detail |
|---|---|---|
| `feat/kiln-compile-plugin` | FAILED | corrupt `1b1983f8…`, abort |
| `feat/kiln-v11` | FAILED | corrupt `1b1983f8…`, abort |
| `feat/recoverable-runs` | **CLEAN** | `c59f7df4` |
| `feat/verifiable-receipts` | FAILED | corrupt `7ec0c640…`, abort |
| `feat/console-run-recovery` | **CLEAN** | `9993547e` |
| `feat/exit-durable-runs` | **CLEAN** | `49235ec6` — clears the round-33 FAILED verdict via the `805f4104…` repair |
| `feat/honest-journal-rows` | **CLEAN** | `9a0dce97` |

CLEAN 4 / CONFLICT 0 / FAILED 3 (round 33: CLEAN 3 / FAILED 4). No conflict was resolved or forced;
failed merges were aborted. Final scratch3 tip `9a0dce97…`; full output in `merge-log3.txt`.

**fsck:** round-33 after-state 1,233 `error:` / 1,234 lines; after the `805f4104…` repair and before
the scratch merges 1,174 / 1,175; final after merges 1,187 / 1,188 (the +13 are new scratch3
reflog/merge references) — net −46 error lines versus round 33.

**Remaining blockers:** the tree `1ab211f0…` (§9); the commits `1b1983f8…` and `7ec0c640…`;
the four recovered commits' root trees; §3/§7's six plus one unreadable blobs. `main` stayed at
`8a6092cf`; `git show-ref --heads` emitted zero bytes of stderr both before and after (verified).
Fallback unchanged: operator fetch from the canonical remote, else an honestly-labelled
tree-level integration from readable tips; neither was performed.
