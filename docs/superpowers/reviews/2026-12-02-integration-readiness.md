# Integration readiness — six APPROVED-but-unpushed branches (2026-12-02)

**Scope:** report + scratch git simulation only. No push, no merge into `main`, no commits on any real branch, no `cargo` build, no deploy, no device change. All merges below were performed with `--no-commit --no-ff` in a throwaway worktree and then discarded; **no code was resolved or force-merged**.

**Baseline:** repo `/home/zss/summrise-product`, `main` HEAD `8a6092cfbff379968ee644c306090ce41867778a`. Main worktree had pre-existing dirty WIP (11 modified + 22 untracked paths) which was recorded before starting and verified byte-identical after cleanup. It was never touched.

> ## ⚠ OPERATOR ACTIONS ONLY
> **Merge into `main`, push, canary/deploy, and any runtime pointer/OS change are operator-only actions.** This document is readiness evidence, not an authorization. Nothing here has been pushed or merged. Every branch's own closeout also marks device acceptance / canary / hosted deploy / Windows-native supervision as **operator-gated and unexecuted** (see §5).

---

## 1. Verified branch tips and base facts

| Branch | Expected tip | Actual tip | Stated base | `merge-base(main,branch)` | main ancestor of branch? |
|---|---|---|---|---|---|
| `feat/kiln-compile-plugin` | `f9864c14` | `f9864c14` ✅ | `ea67b09f` | `8a6092cf` | yes |
| `feat/kiln-v11` | `ca2e75a6` | `ca2e75a6` ✅ | `f9864c14` | `8a6092cf` | yes |
| `feat/panel-stage3` | `dff703b2` (code/gate HEAD `6176ce20`) | `dff703b2` ✅ | `0f1b9822` | `8a6092cf` | yes |
| `feat/helper-integration` | `2e862365` / `ce3e3cf2` | `ce3e3cf2` ✅ (`2e862365` is an ancestor) | `8a6092cf` | `8a6092cf` | yes |
| `feat/console-trust` | `1eeb704d` | `1eeb704d` ✅ | `8a6092cf` | `8a6092cf` | yes |

Ancestry results (`git merge-base --is-ancestor`):

- `ea67b09f` → ancestor of `feat/kiln-compile-plugin` **and** `feat/kiln-v11`; **not** ancestor of `main`.
- `f9864c14` (kiln-compile-plugin tip) → ancestor of `feat/kiln-v11`; **not** ancestor of `main`, `panel-stage3`, `helper-integration`, or `console-trust`.
- `0f1b9822` → ancestor of `feat/panel-stage3`; **not** ancestor of `main`, `kiln-v11`, `helper-integration`, or `console-trust`.
- `8a6092cf` → ancestor of **all five** branches; each branch's merge-base with `main` is exactly `8a6092cf` (all five diverge linearly from main).

**Mandatory partial order:** `kiln-compile-plugin` **must precede / be subsumed by** `kiln-v11`, because `f9864c14` is already an ancestor of `ca2e75a6`. The other three branches are mutually independent of the kiln line and of each other (zero shared paths, §4) and can be merged in any order. The stated base labels `ea67b09f` / `0f1b9822` are in-branch commits, not merge bases with `main`, so they impose no additional ordering constraint.

---

## 2. Exact merge order and rationale

1. `feat/kiln-compile-plugin` (`f9864c14`) — foundational V1 crate set (kiln, plugin-sdk, plugin-host, broker, SSH exec/profiles).
2. `feat/kiln-v11` (`ca2e75a6`) — built directly on the V1 tip; honors the dependency. Merging V1 first makes V1 a strict subset of V1.1, so no V1 work is lost and no V1↔V1.1 semantic conflict can arise.
3. `feat/panel-stage3` (`dff703b2`) — device panel/activity-contract/workspace preview line; independent of kiln.
4. `feat/helper-integration` (`ce3e3cf2`) — desktop helper + installer/shell line; independent of the above.
5. `feat/console-trust` (`1eeb704d`) — console workspace-ownership/trust line; independent of the above.

Steps 3–5 are commutative with respect to file overlap; this order is chosen only to follow the task's recommended sequence and to leave the trust-boundary change last as the smallest, most security-sensitive delta.

**Method note — why each step was reset to a clean `8a6092cf` base.** A `git merge --no-commit` sets `MERGE_HEAD`; a second `git merge` is refused with `fatal: You have not concluded your merge (MERGE_HEAD exists). Please, commit your changes before you merge.` (verified empirically in the scratch worktree). Stacking cumulative merges would therefore require committing on the scratch branch, which this read-only task forbids. Each branch was consequently merged against a clean main HEAD and the scratch tree reset before the next branch. Cross-branch interactions are covered explicitly by the overlap analysis in §4 rather than by stacked merges.

---

## 3. Per-merge result table

Scratch worktree: `.superpowers/worktrees/integration-sim`, branch `integration-sim`, created at `8a6092cf` and removed afterward. Command form: `git merge --no-commit --no-ff <branch>`.

| # | Branch (tip) | Result | Conflicts | Files changed | Notes |
|---|---|---|---|---|---|
| 1 | `feat/kiln-compile-plugin` (`f9864c14`) | **CLEAN** | 0 | 48 | "Automatic merge went well; stopped before committing as requested" |
| 2 | `feat/kiln-v11` (`ca2e75a6`) | **CLEAN** | 0 | 49 | Same; adds `docs/superpowers/reviews/2026-12-02-kiln-v1-1.md` on top of V1's 48 |
| 3 | `feat/panel-stage3` (`dff703b2`) | **CLEAN** | 0 | 63 | `device/Cargo.lock` modified; heavy docs/fixtures/scripts added |
| 4 | `feat/helper-integration` (`ce3e3cf2`) | **CLEAN** | 0 | 28 | Installer/desktop/shell helper line |
| 5 | `feat/console-trust` (`1eeb704d`) | **CLEAN** | 0 | 17 | Console ownership/trust line |

`git status --short` was captured after every merge; `git diff --name-only --diff-filter=U` returned **empty for all five**. Full raw output is in the gitignored evidence log `.superpowers/sdd/integration-check-report.md` (sections "Sequential merge simulation" and "Branch tips + ancestry").

**Conflict hunks requiring resolution guidance: none.** No merge produced a conflicted file, so no hunk-level trivial/semantic resolution advice is needed for the pairwise merges. The trivial-vs-semantic classification below therefore applies to the *shared paths* that would be the conflict sites in any future cumulative integration (§4), not to an observed conflict.

---

## 4. Overlap analysis and trivial-vs-semantic classification

Method: `git diff --name-only main...<branch>` per branch, then intersect.

- Distinct files across all five branches: **156**.
- Files touched by 2+ branches: **47 entries** (one file touched by 3 branches, 46 by 2).
- Pairwise overlap counts:

| Pair | Shared files |
|---|---|
| `kiln-compile-plugin` ↔ `kiln-v11` | 48 |
| `kiln-compile-plugin` ↔ `panel-stage3` | 1 (`device/Cargo.lock`) |
| `kiln-v11` ↔ `panel-stage3` | 1 (`device/Cargo.lock`) |
| every other pair (panel/helper/console vs each other or vs kiln) | 0 |

### 4.1 The only cross-independent shared file — `device/Cargo.lock` (3 branches)

- **Classification: TRIVIAL (generated lockfile), with one semantic caveat.**
- Touched by `kiln-compile-plugin`, `kiln-v11`, and `panel-stage3`. Three independent lockfile updates for new workspace members/dependencies will collide textually; Git can often auto-merge the additive hunks, but if it does not, **do not hand-edit the lock** — regenerate it from the integrated `device/` tree (`cargo update`/`cargo check` by the operator, subject to the task's cargo guard: quiet host, `--offline -j 2`, one cargo at a time, ≥1200 MB free).
- Caveat: after regeneration, confirm no dependency version regressed and the `kiln-v11` gate condition "no dependency/lockfile change" still holds for its own assertions; a lockfile regenerated for integrated dependencies is expected, but the V1.1 honesty evidence was captured on its own lock.
- Guidance: accept the regenerated lock as generated output; re-run the per-branch gates in §5 against the integrated tree.

### 4.2 The 46 kiln-pair overlaps — SEMANTIC-type paths, but linearly dependent

These are shared between `kiln-compile-plugin` and `kiln-v11` only:

- `device/Cargo.toml`, `device/core/src/capabilities/plugins.rs`, `device/core/src/plugins.rs`
- `device/kiln/Cargo.toml`, `device/kiln/src/*.rs`, `device/kiln/src/bin/*.rs`, `device/kiln/tests/*.rs`
- `device/plugin-host/Cargo.toml`, `device/plugin-host/src/*.rs`, `device/plugin-sdk/Cargo.toml`, `device/plugin-sdk/src/*.rs`, `device/plugin-sdk/tests/broker.rs`
- `docs/PLUGINS.md`, `docs/superpowers/plans/2026-11-30-*.md`, `docs/superpowers/specs/2026-11-30-*.md`
- `examples/plugins/kiln/*`
- `.superpowers/sdd/2026-11-30-kiln-compile-plugin-v1/canary-checklist.md`

**Classification:** the Rust source/manifest paths are SEMANTIC by nature; the docs/examples/checklist paths are TRIVIAL. However, because `f9864c14` is an ancestor of `ca2e75a6`, these are **not independent edits** — `kiln-v11` already contains the entire V1 tree plus its own deltas. Merging V1 first makes these paths fast-forward-equivalent; **no manual conflict resolution is expected**. Do not treat the 48 shared paths as 48 conflicts. If a future rebase (rather than merge) is used, keep the V1.1 versions of all shared Rust files.

### 4.3 Files that look shared but are not

No shared source file exists between `panel-stage3`, `helper-integration`, and `console-trust`, or between any of them and the kiln line. Their merge order is therefore free. The per-branch modified-file lists are retained in the evidence log §"Sequential merge simulation" for spot-checking.

---

## 5. Post-merge verification commands (from each branch's closeout gate)

These are the operator's commands to run on the **integrated commit**, not commands run during this read-only check. All use `PATH=/home/zss/.cargo/bin:$PATH`, `-j 2 --offline` where noted, and the cargo-serialization guard `ps -eo comm | grep -cE '^(cargo|rustc)$'` = 0 (plus `free -m` available ≥ 1200 MB for the kiln-v11 gate). Never `--release`.

**`feat/kiln-compile-plugin`** (from `device/`; full local gate + contract suite):
```
cargo test -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host
cargo fmt --check
cargo clippy -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host --all-targets -- -D warnings
# plus plugin-host suite and device/kiln/tests/contract.rs per canary-checklist.md
```

**`feat/kiln-v11`** (7-block whole-branch gate, all previously exit 0):
```
cargo test -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host --offline -j 2
cargo test -p summrise-kiln --test contract --offline -j 2
cargo test -p summrise-kiln --test artifacts --offline -j 2
cargo fmt --all -- --check
cargo clippy -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host --all-targets --offline -j 2 -- -D warnings
cargo check -p summrise-kiln --all-targets --target x86_64-pc-windows-gnu --offline -j 2
cargo check -p summrise-kiln --all-targets --target x86_64-pc-windows-msvc --offline -j 2
```
Evidence: `.superpowers/sdd/kiln-v11-t8-*.log` in that branch's tree. Windows commands are cross-target compilation checks only, not Windows-native runs.

**`feat/panel-stage3`** (3 steps; note the first gate failed at `494d7926` and was fixed test-only at `6176ce20`):
```
scripts/check.sh                                   # 13 steps, exit 0
node scripts/check-activity-contract.mjs && node --test --test-concurrency=1 scripts/*.test.mjs && (cd device/console/web && npm run typecheck && npm test)
SUMMRISE_DEVICE_UI_OUT=/tmp/<out> PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 -- --ignored device_ui_browser_acceptance
SUMMRISE_PANEL_DIR=/tmp/<pages> PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 -- --ignored render_panel_for_review
CHROME=/usr/bin/google-chrome-stable node scripts/layout-gate.mjs /tmp/<pages> 390 1280 1440
```
Node runs with `--test-concurrency=1` (concurrent Chromium launches cause timeouts).

**`feat/helper-integration`** (portable gate at `2e862365`; first gate `674bcc03` failed one deterministic installer test, repaired test-only):
```
scripts/check.sh                                   # 13 steps, workspace 2134 passed / 0 failed
cargo test --manifest-path device/Cargo.toml -p summrise-launch --test installer_upgrade --offline -j 2
cargo fmt --manifest-path device/Cargo.toml --all -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-core … -p summrise-shell --all-targets -- -D warnings
node scripts/check-architecture.mjs
./scripts/verify-linux-unit.sh && ./scripts/verify-macos-plist.sh
npm --prefix device/desktop-electron test && npm --prefix device/desktop-electron run typecheck
cargo xwin check --manifest-path device/Cargo.toml --workspace --all-targets --target x86_64-pc-windows-msvc
cargo xwin build --manifest-path device/Cargo.toml -p summrise-shell --bin summrise-helper --target x86_64-pc-windows-msvc
node scripts/stage-helper-fixtures.mjs --out <evidence-dir>
```
H1 is **not closed on installed devices**; real PID/image/session, native helper exit codes, and Windows install/uninstall remain operator-gated.

**`feat/console-trust`**:
```
cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-console --test console --offline -j 2
cargo test --manifest-path device/Cargo.toml -p summrise-console --test workspace --offline -j 2
cargo fmt --manifest-path device/Cargo.toml -p summrise-console -- --check
cargo clippy --manifest-path device/Cargo.toml -p summrise-console --all-targets --offline -j 2 -- -D warnings
node scripts/check-console-logic.mjs
npm --prefix device/console/web run typecheck
npm --prefix device/console/web test
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser
```

**Integration-level caveat:** each gate was proven on its own branch tip. Re-running them on a merged tree is required because `device/Cargo.lock` is regenerated and because panel/helper/console tests share `scripts/*` and `device/console/web` paths even though the branches' *diffs* do not overlap. No such re-run was performed here (no cargo builds allowed by this task).

---

## 6. Cleanup and safety verification

- Scratch worktree `integration-sim` created at `8a6092cf`, used for all five merges, then `git worktree remove --force` + `git branch -D integration-sim` (both exit 0). No `integration-sim` worktree or branch remains.
- `main` HEAD after cleanup: `8a6092cfbff379968ee644c306090ce41867778a` (unchanged).
- Main worktree `git status --short` after cleanup: identical to the pre-start dirty set (11 `M` + 22 `??` entries). The only intended new path from this task is this untracked report; the raw evidence log lives under gitignored `.superpowers/sdd/`.
- All real branch tips and other agents' worktrees were left untouched; no `git checkout` was performed in any other worktree; nothing was pushed, committed, built, or deployed.

**Bottom line:** all five pairwise merges are clean with zero conflicts. The only shared path requiring operator attention is the generated `device/Cargo.lock` (3 branches); the 48 kiln-pair overlaps are a linear V1→V1.1 dependency, not independent conflicts. Merge/push/deploy remain operator-only actions.
