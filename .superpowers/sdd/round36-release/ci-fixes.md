# CI failure fixes (release/0.3.273, HEAD 7b3a5860)

Source runs: main `46853805790`, tag `v2.0.22` `46854069208`.
CI logs read locally: `/tmp/ci-143365026192.log` (main, Windows job),
`/tmp/ci-143365934650.log` (tag, Windows job), `/tmp/ci-143365026946.log` (Linux test job).
Toolchain: `export PATH=/home/zss/.cargo/bin:$PATH`, cargo 1.98.1, `--offline -j 2`, never `--release`.

## CI failure fixes

### 1. Windows-only E0382 in `device/plugin-host/src/broker.rs` (Windows named-pipe bind)

- **Before** (CI, both runs): `error[E0382]: use of moved value: 'endpoint'`,
  `plugin-host\src\broker.rs:394`: `endpoint: String` moved into
  `tokio::spawn(async move { ... })` at :368, used at :376
  (`ServerOptions::new().create(&endpoint)` inside the listener loop), then used again at :394 in
  `BrokerHandle { endpoint, task }`. `could not compile summrise-plugin-host (lib)`.
  Evidence: `/tmp/ci-143365026192.log:1078-1117`, `/tmp/ci-143365934650.log:1260-1299`.
- **Root cause**: the Windows path's spawned long-lived listener needs the endpoint name to
  re-create pipe instances on every accept; the returned handle also stores it. `String` is not
  `Copy`, so a single move cannot serve both owners. The Unix path is unaffected (its listener is
  created before the spawn and only borrowed there).
- **After**: clone the name for the spawned task before the `async move` (`listener_endpoint =
  endpoint.clone()`); the task uses the clone for pipe re-creation, the handle keeps the original.
  Behavior is unchanged: the task owns its endpoint, the handle owns its own string for `endpoint()`
  and `stop()`. Diff: `device/plugin-host/src/broker.rs:368-379`.
- **Verification**: `cargo xwin check --manifest-path device/Cargo.toml -p summrise-plugin-host
  --offline -j 2` → `Finished dev profile`, exit 0, no `error[`/`warning:` lines
  (`/tmp/ci-fix-xwin-check.log`). Linux `cargo check --workspace ...` also exit 0.

### 2. `mcp::tests::every_schemas_required_set_is_the_parsers_required_set`

- **Before** (CI and reproduced locally, `/tmp/ci-fix-baseline-tests.log`):
  panic at `device/src/mcp.rs:7921`: `runs.exec: the schema offers ["idempotency_key", "wait"],
  which this table does not classify`.
- **Root cause**: stale test table, not a schema/parser defect. The schema in
  `device/core/src/capabilities/runs.rs:80-89` declares both optional properties, and the parser
  `RunsExecArgs` in `device/device/src/capabilities/runs.rs:4826-4839` has
  `idempotency_key: Option<String>` and `wait: Option<bool>` with `#[serde(default)]`. The feature
  intent (recoverable-runs) is genuinely supported; only the test's classification table was
  behind. No production code was changed.
- **After**: added `"idempotency_key"` and `"wait"` to the runs.exec optional-field list in the
  test's table (`device/device/src/mcp.rs:7822-7838`).
- **Verification**: targeted test `ok`, 2/2 targeted tests pass (`/tmp/ci-fix-after-tests.log`).

### 3. `mcp::tests::the_tool_list_is_exactly_the_registrys_tools`

- **Before** (CI and reproduced locally, `/tmp/ci-fix-baseline-tests.log`): panic at
  `device/src/mcp.rs:3453`, `left` (wire `tools/list`) contains `runs.status` between `runs.get` and
  `system.process_list`, `right` (test's expected mirror of the registry) does not.
- **Root cause**: stale hardcoded expected array in the test. `tools/list` is a reading of
  `summrise_core::registry::CAPABILITIES` (`device/device/src/mcp.rs:4-5`), which already lists
  `runs.status` (`device/core/src/registry.rs:282`); the tool is implemented in
  `device/device/src/capabilities/runs.rs` (runs_status tests, production caller at :1079) and the
  console already calls it (`device/console/web/src/runStatus.ts`). Removing it from the wire would
  hide an implemented read-only tool; the test mirror was the wrong side. No production code changed.
- **After**: added `"runs.status"` to the expected array at `device/device/src/mcp.rs:3487-3490`.
- **Verification**: targeted test `ok`, 2/2 targeted tests pass (`/tmp/ci-fix-after-tests.log`).

## Full verification evidence

- Targeted tests, before fix: `test result: FAILED. 0 passed; 2 failed; 1148 filtered out`, exit 101
  (`/tmp/ci-fix-baseline-tests.log`). Command used libtest's multi-filter form after `--` (cargo
  accepts only one positional TESTNAME).
- Targeted tests, after fix: `test result: ok. 2 passed; 0 failed; 1148 filtered out`, exit 0
  (`/tmp/ci-fix-after-tests.log`).
- `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline
  -j 2 --no-run`: `Finished test profile`, exit 0 (`/tmp/ci-fix-norun.log`).
- `cargo check --manifest-path device/Cargo.toml --workspace --offline -j 2`: `Finished dev profile`,
  exit 0 (`/tmp/ci-fix-workspace-check.log`).
- `cargo fmt --manifest-path device/Cargo.toml --all --check`: exit 0 (`/tmp/ci-fix-fmt.log`).
- `cargo clippy --manifest-path device/Cargo.toml --workspace --offline -j 2 -- -D warnings`:
  `Finished dev profile`, exit 0 (`/tmp/ci-fix-clippy.log`).
- `cargo xwin check --manifest-path device/Cargo.toml -p summrise-plugin-host --offline -j 2`:
  exit 0, no warnings (`/tmp/ci-fix-xwin-check.log`). No clang/LLVM environment blocker encountered.

## Residual risk

- xwin `check` type-checks the cfg(windows) path but does not link a Windows binary or run the
  Windows job; the GitHub Windows build remains the authoritative confirmation.
- Only the two named mcp tests were re-run after the change; the wider device suite was not re-run
  here (the changes are confined to test tables and a Windows-only clone).
