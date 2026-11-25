# task-23 — txn 能力名派生自注册表

- Worktree: `/home/zss/summrise-product/.superpowers/worktrees/txn-names`
- Branch: `fix/txn-names` (base `8d3b0434` = integration HEAD)
- Scope: `device/device/src/capabilities/txn.rs` only; no tool-surface or behavior change.

## Root cause

`device/device/src/capabilities/txn.rs` kept a second copy of the tool names:

```rust
pub const NAMES: &[&str] = &["txn.begin", "txn.commit", "txn.abort"];
```

The other 13 capabilities derive `owns()` / `names()` from `CAPABILITY.tools`.

## TDD — RED

Changed `the_router_names_exactly_the_three_transaction_tools` to derive its expectation from
`summrise_core::capabilities::txn::CAPABILITY.tools` (the independent source of truth, not the
code under test) and to assert `txn::names()` equals it.

To prove the test catches drift between the two lists, the hardcoded `NAMES` was temporarily
perturbed (`"txn.abort"` → `"txn.cancel"`) and the test run:

```
test capabilities::txn::tests::the_router_names_exactly_the_registrys_transaction_tools ... FAILED
assertion `left == right` failed: the router reads the registry's list, not a second copy
  left: ["txn.begin", "txn.commit", "txn.cancel"]
 right: ["txn.begin", "txn.commit", "txn.abort"]
test result: FAILED. 0 passed; 1 failed; 0 ignored; 888 filtered out
```

The perturbation was scaffolding only and was reverted before the fix.

## GREEN

Deleted `NAMES`; `owns()` and `names()` now read `CAPABILITY.tools`, exactly like all 13 sibling
capabilities. Targeted test:

```
test capabilities::txn::tests::the_router_names_exactly_the_registrys_transaction_tools ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 888 filtered out
```

Full suite with an isolated target dir (`CARGO_TARGET_DIR=/tmp/txn-names-target`):

```
test result: ok. 887 passed; 0 failed; 2 ignored; 0 measured (unittests)
... integration binaries: 2/3/1/1/2 passed, 0 failed
EXIT=0
```

One-line test result: **887 passed; 0 failed; 2 ignored (unit tests) + all integration test binaries pass, exit 0**.

## Acceptance commands

| Command | Exit | Notes |
|---|---|---|
| `cargo test -p summrise-device` (isolated target dir) | 0 | 887 passed, 0 failed, 2 ignored |
| `cargo fmt --all -- --check` | 0 | clean |
| `git diff --check` | 0 | clean |

### Concern: shared `CARGO_TARGET_DIR` contention (environmental)

Runs using the designated shared target dir
`/home/zss/summrise-product/.superpowers/worktrees/ux-cycle-01/device/target` showed two *different*
sets of failures across runs (4 plugin `CommandMissing ... (deleted)` failures, then 8 permission-mode
failures). `ps` confirmed another agent was concurrently compiling the same `summrise_device` test
binary into that directory; the binary was replaced between compile and run, so `current_exe()`-based
tests (plugin subprocess spawn, 0700/0600 assertions) failed. The same suite with a private target
dir passed completely, and both failures sets disappeared. Not caused by this change; no production
code was touched beyond the names derivation.

## Diff path

`git diff` from `8d3b0434`: `device/device/src/capabilities/txn.rs`
(+16 / -7): import `CAPABILITY`; remove `NAMES`; `owns()`/`names()` derive from
`CAPABILITY.tools`; test expectation derives from the registry.

## Concerns

1. Shared target-dir contention makes the designated `cargo test` command flaky while sibling agents
   build concurrently; isolated-target run is the reliable green evidence.
2. No tool names, order, schemas, or behavior changed; the test rename is descriptive only.
