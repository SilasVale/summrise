# Ref and object corruption after the 2026-12-01/02 data loss — audit and repair

**Scope:** local repository `/home/zss/summrise-product` only. No push, no merge into `main`, no
deploy, no device change. Evidence (fsck log, ref dumps, per-branch damage map) is gitignored under
`.superpowers/sdd/round29-ref-recovery/`.

## 1. What was found

`git show-ref --heads` aborted with `bad ref refs/heads/feat/honest-journal-rows (0000…)`, and
`git fsck --full` exits 128 on corrupt loose objects. Four branch refs and one worktree metadata
file were zero-filled after the loss; the git object database itself has corrupt or missing objects.

- Corrupt refs: `feat/honest-journal-rows`, `feat/restart-safe-runs`, `feat/landing-preflight`,
  `fix/kiln-task3-minors` (ref files zero-filled). `feat/authorization-card` pointed at corrupt
  commit `0bba22b1`.
- Worktree metadata: `.git/worktrees/client-run-limits/HEAD` was all NUL bytes; the worktree
  `.git` file was intact. That worktree had **40 tracked files deleted**; the branch itself was
  intact.
- Object database: `git fsck --full` (log `.superpowers/sdd/round29-ref-recovery/fsck.log`)
  reports **208 unique corrupt/missing objects** in 628 errors before aborting, so 208 is a lower
  bound. The aborted object is `1a4c21b5…`.

## 2. Ref and worktree repairs (all local, reversible)

The three zero-filled refs retained their reflog tips, and the tips are readable commits whose
trees read cleanly. Each ref was rewritten atomically to the reflog tip:

| Branch | Source | New tip | Verification |
|---|---|---|---|
| `feat/honest-journal-rows` | reflog `… correct the journal census file count` | `ab60792e` | 753 files; `git log` works; matches plan 2026-12-07 "TRUE FINAL HEAD" |
| `feat/restart-safe-runs` | reflog `… record the restart-safe runs gate` | `b17939b1` | 755 files; matches plan 2026-12-06 "TRUE FINAL HEAD" |
| `fix/kiln-task3-minors` | reflog `fix(kiln): harden job store invariants` | `e710cf80` | 727 files |
| `feat/authorization-card` | reflog one commit before the corrupt tip | `f23a967d` | ref resolves, **but its tree is itself damaged** (§3) |

- `feat/landing-preflight`: ref and reflog are zero-filled, no worktree, no `refs/remotes` entry,
  and no mention in `.git/logs/HEAD`; **unrecoverable**. The corrupt ref file was archived under
  `.superpowers/sdd/round29-ref-recovery/feat_landing-preflight.ref.corrupt` and the ref removed so
  every other git command can run.
- `feat/client-run-limits`: worktree `HEAD` rewritten to `ref: refs/heads/feat/client-run-limits`;
  40 deleted tracked files restored from the index (`git checkout -- .`); worktree clean.
- `feat/authorization-card` worktree: 100 deleted tracked paths restored from its index; its one
  staged local change (`2026-12-12-authorization-cards.md`) was left untouched.
- Three stale worktree registrations (no directory) were pruned: `kiln-supervisor-gate`,
  `ux-cycle-01`, `landing-preflight`.

After repair: `git show-ref --heads` lists 226 heads with **0 warnings**; `git worktree list` has
**0 error/prunable entries**; the three recovered worktrees run `git log`/`git status` again.

## 3. Branch damage matrix (approved-but-unmerged branches)

Method: `git ls-tree -r <branch>` for tree readability, then `git cat-file --batch-check` for every
blob id to find missing objects.

| Branch | Tip | Tree read | Damaged paths |
|---|---|---|---|
| `feat/kiln-compile-plugin` | `f9864c14` | ok | missing blob `device/kiln/src/scripts.rs` |
| `feat/kiln-v11` | `ca2e75a6` | ok | missing blob `device/kiln/src/scripts.rs` (same oid) |
| `feat/panel-stage3` | `dff703b2` | ok | none |
| `feat/panel-stage4` | `f81aeb1b` | ok | none |
| `feat/helper-integration` | `ce3e3cf2` | ok | missing blob `device/shell/tests/fixtures/runtime-stop-fixture.nsi` |
| `feat/console-trust` | `1eeb704d` | **FAILS** | corrupt object `5c17eb1b` (tree read aborts) |
| `feat/recoverable-runs` | `a7b383e1` | ok | none |
| `feat/verifiable-receipts` | `381aae22` | ok | none |
| `feat/console-run-recovery` | `cd188f1b` | ok | none |
| `feat/exit-durable-runs` | `204c5372` | **FAILS** | corrupt object `d11057f1` (tree read aborts) |
| `feat/client-run-limits` | `fa69f7f9` | ok | 4 missing blobs: `RunForm.tsx`, `RunForm.integration.test.tsx`, `runHonesty.ts`, `device/src/mcp.rs` |
| `feat/honest-journal-rows` | `ab60792e` | ok | none |
| `feat/restart-safe-runs` | `b17939b1` | ok | none |
| `feat/authorization-card` | `f23a967d` | **FAILS** | corrupt object `063245dc`; 2 missing blobs |

**Consequence for integration:** the 2026-12-02 integration-readiness report ("all five merges
clean") no longer holds for `feat/console-trust` and `feat/exit-durable-runs`, and the kiln/helper/
client-run-limits branches would merge with missing-file holes. Those branches must not be merged
or pushed until their objects are restored. The operator-only merge gate still applies to all.

## 4. Recovery candidates (not attempted in this round)

- Missing blobs (not corrupt ones) are the cheapest: if the exact file still exists in a worktree,
  `git hash-object` reproduces the object when its content is byte-identical to the recorded id;
  the damaged-file list above names the paths to check.
- Corrupt objects whose content exists elsewhere in history (same blob in another branch) can be
  re-derived from those trees.
- No object-level repair was attempted here: no `git fsck --lost-found`, no object deletion, no
  pack rewrite, no remote fetch. Nothing was pushed.

## 5. Unexecuted

- Full `git fsck` repair/backup; object reconstruction; `git gc`; any push; any merge into `main`.
- Windows-native or device-level checks: not applicable to this repository-only audit.
