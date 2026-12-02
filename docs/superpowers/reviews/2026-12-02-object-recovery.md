# Object recovery after the 2026-12-01/02 data loss — round 2

**Scope:** local object database of `/home/zss/summrise-product` only. No push, no merge into `main`,
no deploy, no pack rewrite, no pruning. Evidence under the gitignored
`.superpowers/sdd/round30-object-recovery/` (fsck logs, quarantine of the corrupt originals, salvage
dry-run, per-branch state).

Continues `2026-12-02-object-corruption-after-loss.md` (round 29): that round repaired the refs and
worktrees and mapped the damage; this round rebuilds what the worktrees can prove.

## 1. Recovered objects (13, all verified)

A blob is rebuilt only when a file in a worktree hashes byte-identically to the missing id; a tree is
rebuilt only when a fresh index for the owning worktree produces that exact tree id. Each corrupt
original was moved to `objects-quarantine/` first; after writing, `git cat-file -t` must name the
object type before the branch is re-tested.

| Object | Type | Rebuilt from | Branches it unblocks |
|---|---|---|---|
| `bdd4872b…` | blob | `device/kiln/src/scripts.rs` (device-panel-ai-workspace, kiln-v11) | kiln-compile-plugin, kiln-v11 |
| `c5f964a4…` | blob | `device/shell/tests/fixtures/runtime-stop-fixture.nsi` | helper-integration |
| `9390a98b…` | blob | `device/console/src/devices.rs` | authorization-card |
| `78767da7…` | blob | `device/console/tests/workspace.rs` | authorization-card |
| `6aebc079…` | blob | `device/device/src/capabilities/runs.rs` | exit-durable-runs |
| `0e082040…` | blob | `device/console/web/src/ConnectSheet.tsx` | authorization-card |
| `5c17eb1b…` | tree | `git write-tree --prefix=device/` (console-trust index) | console-trust |
| `d11057f1…` | tree | `… --prefix=device/device/src/` (exit-durable-runs) | exit-durable-runs |
| `063245dc…` | tree | `… --prefix=device/console/web/scripts/` (authorization-card) | authorization-card |
| `2629c1e0…`, `042eb201…` | tree | console-trust index, second pass | console-trust |
| `d9efcfea…`, `f8b2f27d…` | tree | exit-durable-runs index, second pass | exit-durable-runs |

## 2. Two traps this round exposed

- `git cat-file -e <oid>` exits 0 for a **corrupt** loose object (it checks presence, not readability).
  Only `git cat-file -t`/`-s` prove an object is readable; round 29's "cat-file OK" lines were not
  proof.
- `git write-tree` on the *existing* index reuses the index's cached-tree extension and **prints the
  expected id without writing the missing object**. The rebuild therefore uses a throwaway index
  (`GIT_INDEX_FILE=/tmp/…`, populated with `git -C <worktree> update-index --index-info` from
  `git ls-files -s`), which has no cache tree and materialises every tree from the index entries. The
  printed root tree must equal `git rev-parse <branch>^{tree}`.

## 3. State after recovery

- **12 of the 14 approved-but-unmerged branches are now fully readable** (recursive `ls-tree` exits 0,
  every blob resolves): kiln-compile-plugin, kiln-v11, panel-stage3, panel-stage4, helper-integration,
  console-trust, recoverable-runs, verifiable-receipts, console-run-recovery, exit-durable-runs,
  honest-journal-rows, restart-safe-runs.
- **Still damaged — within these 14 approved branches, 6 blobs are unreadable** (each is present
  as a corrupt loose object; no readable copy exists locally):
  - `feat/client-run-limits` (`fa69f7f9`): `RunForm.tsx 5eafddec…`, `runHonesty.ts 9f36547e…`,
    `RunForm.integration.test.tsx efcbe6bb…`, `device/src/mcp.rs 388717b3…`
  - `feat/authorization-card` (`f23a967d`): `device/console/web/src/api.ts e837e432…`,
    `authCard.ts ab6e909a…`
- **`git fsck --full` still exits 128**: 195 unique corrupt/missing ids in 589 errors (was 208; the 13
  rebuilt are gone). They are the residue of the lost branches/history, not of the approved branch
  tips above.
- **Salvage attempt:** all 197 then-corrupt loose objects were run through zlib inflate in several
  modes (whole stream, raw deflate, header-offset scan) with a SHA-1 check on the result
  (`salvage.py`, `salvage-dryrun.txt`): **0 recoverable** — their byte streams are zeroed/garbled, not
  merely mis-headered.
- **Copy search:** every worktree and every local clone was searched for byte-identical copies of the
  8 then-missing blobs; two were found (`runs.rs`, `ConnectSheet.tsx`) and rebuilt. The remaining six
  have no readable local copy (their corrupt loose files are still on disk; `git cat-file -t` fails
  on them).

### 3a. Outside the approved-branch set (found by the independent review)

The audit above is scoped to the 14 approved-but-unmerged branches. A read-only scan of all 226 heads
during the independent review found damage the round did not cover, which is recorded here rather than
silently omitted:

- A 7th unreadable blob, `3036b2efb763e611e95fe31626c6605d6b71e18f`
  (`device/console/web/dist/index.html`), fails `git cat-file -t` with an inflate error and is
  referenced by `console/files-upload` and `console/page-title`.
- Four further branches fail a recursive tree read with corrupt tree objects:
  `feat/shell-free-work-context` (`1a4c21b5…`), `fix/kiln-docs-cites` (`1a0a0d6b…`),
  `fix/kiln-harden-logs` (`8fd74c12…`), `fix/kiln-integration-summary` (`b0d667ae…`).

None of these is among the 14 branches this round repaired, so the repaired-branch table stands; a
follow-up round must map and repair this out-of-scope set the same way.

## 4. Consequence and next step

Round 29's warning that `console-trust` and `exit-durable-runs` could not be tree-read is now
**cleared**: both branches are intact and can be re-assessed for integration. `client-run-limits` and
`authorization-card` must **not** be merged or pushed until their six blobs are restored from a
backup/another machine; their worktrees still contain older file contents, not the missing versions.

Merge/push/deploy remain operator-only actions and were not performed.

## 5. Unexecuted

- No object-level reconstruction of the remaining 195 corrupt ids (no content source found).
- No pack rewrite, `git gc`, prune, fsck repair, fetch, push or merge.
- No repair of the out-of-scope damage in §3a (that is the next round's task).

## 6. Independent review

An independent read-only reviewer (`opencode-go-vps` / `hy4-flash` / `reasoning_effort=max`) verified
eight claims against the repository at `cf39d196`. Claims 1–3 and 5–8 PASS: the 6 blob ids and 7 tree
ids are readable and correctly typed; the 12 branches tree-read cleanly; `fsck-final.log` is 590 lines
with 195 distinct ids and ends in `fatal`; the quarantine holds 13 files; the salvage dry-run reports
`healthy=1740 salvageable=0 dead=197`; `show-ref` and `worktree list` are warning-free. Claim 4 (the
still-damaged set) FAILED as written because it was not scoped: the reviewer's scan of all 226 heads
found the 7th blob and the four tree-broken branches now recorded in §3a, and found that the worktrees
hold older contents than the missing ids (`mcp.rs e96a80db…` vs `388717b3…`, `api.ts b87a3a91…` vs
`e837e432…`, `authCard.ts c161a61f…` vs `ab6e909a…`), so "not present anywhere" was reworded to "no
readable local copy" and the approved-branch scope was made explicit. The document above is the
corrected version.

## 7. Round-31 addendum: the out-of-scope set (2026-12-02)

The round-31 repair applied the same rules to the damage recorded in §3a: quarantine the corrupt
loose object, rebuild only from a byte-identical worktree file or from a fresh
`GIT_INDEX_FILE` `write-tree` whose root equals `git rev-parse <branch>^{tree}`, verify
`git cat-file -t`, then re-read the branch.

**Repaired (8 tree objects):** `fix/kiln-docs-cites` (`1a0a0d6b`, `d15cb4e2`, `453bfc14`,
`b0d667ae`, `66b27e9a`), `fix/kiln-harden-logs` (`8fd74c12`, `d4b10f5b`, `8f9fa66a`). Repaired tree
`b0d667ae` also cleared `fix/kiln-integration-summary` — three of the four branches now pass
`ls-tree -r` (745 / 745 / 742 files). Evidence:
`.superpowers/sdd/round31-out-of-scope/`.

**Still damaged, no local proof available:**

- blob `3036b2ef…` (`device/console/web/dist/index.html`, on `console/files-upload` and
  `console/page-title`) — no byte-identical copy in any worktree or local clone; it stays corrupt.
- `feat/shell-free-work-context` — its tip commit `1a4c21b5…` is corrupt (the reflog's previous tip
  `8582e08e…` is readable), and that parent's `device/core/src` tree `108d355a…` cannot be reproduced
  from any local worktree (the worktree content yields `3337c5ef…`). The corrupt tip and tree were
  quarantined, not deleted, and the branch ref now points at the readable parent `8582e08e` (the lost
  tip bytes are archived at `.superpowers/sdd/round31-out-of-scope/branch-ref.lost-tip`). Its worktree
  keeps the lost commit's staged delta (`docs/superpowers/reviews/2026-12-10-shell-free-work-context.md`),
  so nothing of that commit is discarded from the working tree.

**fsck after this round:** exits 128 with 1919 `error:` lines and 1 `fatal:`, 186 distinct corrupt or
missing ids (was 195) — the nine reduced ids are the eight rebuilt trees plus the quarantined
`108d355a`.

Nothing was pushed, merged or deployed; no pack rewrite and no commit reconstruction was attempted.

**Review correction (same round):** accepting task-4, the independent reviewer found that
quarantining the corrupt tip had made `git show-ref --heads` emit a bad-ref warning (111 bytes),
contradicting the "warning-free" statement inherited from §6. The lost ref bytes were archived and the
branch was repointed to its readable parent; `git show-ref --heads` now emits zero bytes of stderr
again (verified), and `git worktree list` has no error or prunable entry. The §6 statement is
therefore true again as of this addendum, not silently retained.

## 8. Round-32 addendum: the shell-free tip is recovered by hash proof

`feat/shell-free-work-context`'s lost tip `1a4c21b5…` was reconstructed, not guessed. The commit
object is content-addressed, so a candidate is accepted only when its SHA-1 equals the lost id. The
exact 308-byte commit was built from the reflog facts and the worktree index that round 31 had already
materialised:

- tree `839e45d0…` (round-31 fresh-index `write-tree`; verified type `tree`),
- parent `8582e08e…`,
- author = committer = `SilasVale <38638768+SilasVale@users.noreply.github.com> 1796126182 +0000`,
- subject `docs(reviews): cite the delivered work-gate lines`, one trailing newline.

`git hash-object -t commit` and an independent `sha1("commit 308\0" + bytes)` both produce
`1a4c21b53904ab64dd757614350f55f6e1ff0712`; the five near-miss variants are recorded in
`.superpowers/sdd/round32-shellfree/reconstruction.md`. The ref was moved back atomically from
`8582e08e` to the recovered commit; `git cat-file -t` says `commit`, `git log -1` shows the right
parent/tree/date/message, `ls-tree -r` lists 271 files, the worktree is clean, and `show-ref --heads`
emits zero stderr. The corrupt originals stay quarantined under round 31's evidence.

This clears the shell-free loss recorded in §7; the remaining known loss is the `3036b2ef…` blob and
the six missing blobs in §3/§7, none of which has local proof.
