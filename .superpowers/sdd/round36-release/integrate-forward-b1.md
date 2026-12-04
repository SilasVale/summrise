# Integrate Forward B1 (task-448, round 36)

Date 2026-12-04. Single git writer `integrator-forward-b1`; push to `main` authorized; no tag.

## What landed

Base: `origin/main` = `2094257e1cb1d1da12afec300c9d68548653a2db` (`build(installer): always carry the pinned headless-shell browser pack`; includes `6a566e0b` panel P2 and `a1a5ea8d` a11y gate CI). `git fetch origin main` hit a transient GnuTLS `recv error (-110)`; the local `origin/main` ref already matched the advanced main described in the task (P0 browser pack + panel P2), so integration proceeded from that ref. No source worktree or dirty `docs/goal-loop-recovery` tree was touched.

Worktree: `/tmp/integrate-forward-b1`, branch `integrate/forward-b1`. Cherry-picks, in order:

| Source commit | Integrated commit |
|---|---|
| `87c64b7c04a6f1491d81c9d8e6c050d2d9ecb6b0` (B1 implementation; base `681185e7`) | `737add67` |
| `2f7f0d68f192b2c53d4f3790682fafeb4cbdf84f` (review fixes, APPROVED in `review-forward-b1-fix.md`) | `4edf0175` |

A docs-only commit `8697d0c2` (`docs: document the device browser pack and discovery`) landed on remote main between the first push attempt and the successful push; the two cherry-picks were rebased onto it. The `device/` tree diff is byte-identical before and after the rebase (`sha256 6d62f187552374b203143b8f8af89da1acfab32c0e0d6ad99f7e57a6df47401b`), so all gates below apply unchanged to the final code.

Both applied cleanly (no conflict markers, no manual edit). The one overlapping file, `device/device/src/http.rs`, auto-merged: panel P2's test-only change (`>Running</dd>` / build-section assertion at ~line 12456) remains intact in the base and is absent from the integration diff; B1's 7-line additive `forwardEvents` snapshot field remains in the diff at ~line 2141. Both intents preserved. `git diff --check origin/main..HEAD` exits 0. Diff vs base: 16 files, 2130 insertions, 104 deletions. Integrated `forward.rs`, `store.rs`, `forward_allowlist.rs` and `forward_events.rs` are byte-identical (`cmp`) to the APPROVED source worktree `feat/forward-b1`.

## Gates (commands run in `/tmp/integrate-forward-b1`)

| Command | Result |
|---|---|
| `cargo test --offline -j 2 --manifest-path device/Cargo.toml -p summrise-device forward` | **54 passed; 0 failed** with `-- --test-threads=1` (38.48 s). Default-parallel runs on this host gave 53/1: `half_dead_restart_is_bounded_and_a_legacy_rule_gets_no_supervisor` timed out at `forward.rs:2333` (2 s gate wait). |
| `cargo test … -p summrise-device event_log` | 6 passed; 0 failed, exit 0 |
| `cargo test … -p summrise-device update_audit_creates_a_missing_data_directory` | 1 passed; 0 failed, exit 0 |
| `cargo test … -p summrise-device --test forward_wire` | 2 passed; 0 failed; 1 ignored (needs real sshd), exit 0 |
| `cargo fmt --manifest-path device/Cargo.toml --all -- --check` | exit 0 |
| `cargo clippy --offline -j 2 --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings` | exit 0, no warnings |
| `npm --prefix device/console/web run typecheck` | exit 0 |
| `npm --prefix device/console/web test` | 94 files / 1922 tests passed, exit 0 (`VITEST_POOL_SIZE=2`) |
| `npm --prefix device/desktop-electron test` | 120 tests passed, exit 0 |
| `npm --prefix device/desktop-electron run typecheck` | exit 2 — missing `electron` type declarations from the shared node_modules; the untouched base commit fails identically (48 errors), so this is environmental and B1 touched no desktop-electron file |

Node modules were linked offline from the reviewer's clean export `/tmp/review-b1-clean-2f7f0d68/device/console/web/node_modules`; no `npm install` was needed.

### Parallel-only flake is environmental, not an integration regression

The failing test waits up to 2 s for a probe to reach a test gate. It passes in isolation (1 passed in 2.80 s) and in the serialized 54-test run. Running the unchanged, pre-integration reviewer export `/tmp/review-b1-clean-2f7f0d68` with the **default** parallel settings on this same host also failed (52 passed; 2 failed, including the same test) at load average ~8 — so the failure predates this merge and is host-scheduling sensitivity, not a conflict with panel P2 or the browser pack.

Logs: `/tmp/forward-b1-integration-cargo.log`, `/tmp/forward-b1-integration-cargo2.log`, `/tmp/forward-b1-integration-cargo3.log`, `/tmp/forward-b1-integration-serial.log`, `/tmp/control-b1-forward.log`, `/tmp/forward-b1-integration-npm.log`, `/tmp/half-dead-isolated.log`.

## Push

Direct `git push origin HEAD:main` first hit a non-fast-forward (the docs commit above), then a transient GnuTLS `recv error (-110)`. `scripts/push-via-relay.sh HEAD:main` succeeded: `8697d0c2..4edf0175 HEAD -> main`; `git ls-remote origin refs/heads/main` returned `4edf0175bd152fc3f59572dd9348e5f40891c0c2`, matching local HEAD. No tag was created. This evidence file is added in a follow-up docs commit on the same fast-forward chain.
