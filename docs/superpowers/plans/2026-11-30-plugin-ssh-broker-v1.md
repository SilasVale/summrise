# Plugin SSH Capability Broker V1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let a trusted Summrise plugin execute allowlisted remote argv through a host-mediated `ssh.exec` capability without receiving SSH credentials or bypassing Summrise audit/policy.

**Architecture:** The plugin host creates a per-plugin broker endpoint and call-scoped consent token. A Rust SDK connects to that endpoint; the broker validates plugin id, SSH profile grant, argv policy, and consent before using `russh` to execute a bounded remote command.

**Tech Stack:** Rust 2021, tokio, serde/serde_json, russh, Windows named pipes, Unix sockets, existing Summrise plugin host and audit bus.

**Spec:** `docs/superpowers/specs/2026-11-30-kiln-compile-plugin-design.md`

## Global Constraints

- New runtime, domain, policy, API, and acceptance logic is Rust.
- MCP remains `2025-06-18` over stdio; the broker is a separate local channel, never a network listener.
- Manifests without `capabilities` remain valid and receive no broker authority.
- V1 accepts only the capability name `ssh.exec`; unknown names are refused.
- SSH profiles require key auth and an explicit host-key fingerprint; no password and no trust-on-first-use.
- Plugins never receive profile records, private keys, passwords, or host-key overrides.
- The broker is policy/audit infrastructure, not an OS sandbox; plugin processes remain privileged at install.
- No secret, key path, host path, environment value, or raw argv may appear in audit/error output.

## Review Focus

- A plugin with `ssh.exec` but no grant for `work-build` must be refused before DNS/connect.
- A read-only MCP call token must not authorize a destructive argv prefix, even if the plugin labels it read-only.
- A changed host key must refuse before authentication and must not echo either fingerprint.
- A replayed/expired/wrong-plugin call token must fail closed without executing argv.
- Oversized or credential-shaped stdout/stderr must be bounded and redacted before MCP/audit sees it.

---

### Task 1: Manifest capability and SSH profile contracts

**Files:**
- Modify: `device/core/src/plugins.rs`
- Modify: `device/core/src/capabilities/plugins.rs`
- Create: `device/plugin-host/src/ssh_profiles.rs`
- Test: inline `#[cfg(test)]` modules in the changed files

**Interfaces:**
- Produces: `PluginManifest.capabilities: Vec<String>` with serde default.
- Produces: `PluginCapability::SshExec` parser accepting only `"ssh.exec"`.
- Produces: `SshProfile { id, host, port, user, key_path, host_key, grants }`.
- Produces: `SshGrant { plugin_id, allowed_executables, read_only_prefixes, destructive_prefixes }`.
- Produces: `SshProfileError` with safe display sentences.

- [ ] **Step 1: Write failing manifest tests**

Assert: missing `capabilities` parses; `["ssh.exec"]` parses; `["files.write"]` and duplicate/empty/non-string values are refused; existing hello manifest remains byte-compatible in behavior.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-core plugins::tests`
Expected: FAIL because the manifest field/parser does not exist.

- [ ] **Step 3: Add the capability field and parser**

Add the field with `#[serde(default)]`, preserve `deny_unknown_fields`, and validate capability names in `PluginManifest::check`.

- [ ] **Step 4: Add failing SSH profile tests**

Assert: explicit `host_key` is required; key path is absolute; plugin id/executable/prefixes are non-empty; duplicate profile ids are refused when loading a store; errors contain no key path/host secret.

- [ ] **Step 5: Run profile tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host ssh_profiles::tests`
Expected: FAIL because the module does not exist.

- [ ] **Step 6: Implement profile contracts and validation**

Keep parsing pure; filesystem loading is added in Task 2.

- [ ] **Step 7: Run both focused suites**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-core plugins::tests && PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host ssh_profiles::tests`
Expected: PASS.

- [ ] **Step 8: Commit**

```bash
git add device/core/src/plugins.rs device/core/src/capabilities/plugins.rs device/plugin-host/src/ssh_profiles.rs
git commit -m "feat(plugins): add SSH capability and profile contracts"
```

### Task 2: Owner-only profile store and argv policy

**Files:**
- Modify: `device/plugin-host/src/ssh_profiles.rs`
- Modify: `device/plugin-host/src/lib.rs`
- Test: inline profile/policy tests

**Interfaces:**
- Produces: `SshProfileStore::load(path: &Path) -> Result<Self, SshProfileError>`.
- Produces: `SshProfileStore::authorize(profile_id, plugin_id, argv, requested_destructive) -> Result<SshCommandClass, SshProfileError>`.
- Produces: `enum SshCommandClass { ReadOnly, Destructive }`.
- Consumes: Task 1 contracts.

- [ ] **Step 1: Write failing store/policy tests**

Assert: a valid store loads; group/world-readable profile files are refused on Unix and insecure ACLs are refused on Windows; a plugin without a grant is refused; exact read-only prefix is allowed; exact destructive prefix is classified destructive; a read-only token/request cannot downgrade it; executable/prefix mismatch is refused; malformed/torn store fails closed.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host ssh_profiles::tests`
Expected: FAIL on missing store/policy methods.

- [ ] **Step 3: Implement atomic owner-only loading and policy matching**

Use exact executable equality and argv-prefix matching. Refuse ambiguous matches. Do not log argv values beyond the configured executable/subcommand policy result.

- [ ] **Step 4: Run focused tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host ssh_profiles::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/plugin-host/src/ssh_profiles.rs device/plugin-host/src/lib.rs
git commit -m "feat(plugins): enforce SSH profile grants and argv policy"
```

### Task 3: Broker channel, authentication, and call consent

**Files:**
- Create: `device/plugin-host/src/broker.rs`
- Modify: `device/plugin-host/src/host.rs`
- Modify: `device/plugin-host/src/test_support.rs`
- Test: inline broker tests

**Interfaces:**
- Produces: `BrokerRequest::{SshExec(SshExecRequest)}`.
- Produces: `SshExecRequest { profile, argv, timeout_ms, max_output_bytes, call_token }`.
- Produces: `BrokerResponse::{Ok(SshExecResponse), Refused(SafeBrokerError)}`.
- Produces: `CallTokenRegistry::{issue, consume}` binding plugin id, MCP tool name, destructive consent, expiry.
- Produces: `BrokerServer::bind(endpoint, plugin_id, broker_token, registry, profiles, executor)`.

- [ ] **Step 1: Write failing broker protocol tests**

Assert: wrong broker token is refused; expired/replayed/wrong-plugin call token is refused; read-only token + destructive argv is refused; destructive token + destructive argv reaches the executor; unknown capability/request is refused; output cap is passed to executor.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host broker::tests`
Expected: FAIL because broker module/types do not exist.

- [ ] **Step 3: Implement newline-JSON broker framing and token registry**

Use a local named pipe on Windows and Unix socket on Unix. The endpoint/token are random, per plugin, and never logged.

- [ ] **Step 4: Implement authorization order**

Validate broker token → call token → capability/profile grant → argv class/consent → executor. No filesystem/DNS/SSH work occurs before all policy checks pass.

- [ ] **Step 5: Run broker tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host broker::tests`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add device/plugin-host/src/broker.rs device/plugin-host/src/host.rs device/plugin-host/src/test_support.rs
git commit -m "feat(plugins): add authenticated capability broker channel"
```

### Task 4: Bounded SSH executor

**Files:**
- Create: `device/plugin-host/src/ssh_exec.rs`
- Modify: `device/plugin-host/Cargo.toml`
- Modify: `device/plugin-host/src/broker.rs`
- Test: inline executor tests with a fake SSH peer

**Interfaces:**
- Produces: `trait SshExecutor { fn exec(&self, profile: &SshProfile, argv: &[String], limits: ExecLimits) -> ExecOutcome; }`.
- Produces: `RusshSshExecutor` implementing key auth, explicit host-key verification, bounded stdout/stderr, timeout, and process close.
- Produces: `ExecOutcome { exit_code, stdout, stderr, duration_ms, stdout_truncated, stderr_truncated }`.

- [ ] **Step 1: Write failing executor tests**

Assert: argv is passed without a shell; nonzero exit is data; timeout is typed; output caps are enforced; a host-key mismatch refuses before auth; stderr/stdout redaction removes configured secret patterns.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host ssh_exec::tests`
Expected: FAIL because executor does not exist.

- [ ] **Step 3: Implement the trait and fake executor**

Keep broker tests independent from a real SSH server.

- [ ] **Step 4: Implement `RusshSshExecutor`**

Reuse the workspace's russh version. Verify the profile fingerprint before authentication. Execute argv directly through SSH exec, never through `sh -c`.

- [ ] **Step 5: Run focused tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host ssh_exec::tests && PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host broker::tests`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add device/plugin-host/src/ssh_exec.rs device/plugin-host/src/broker.rs device/plugin-host/Cargo.toml
git commit -m "feat(plugins): execute brokered SSH argv with bounded output"
```

### Task 5: Plugin-host lifecycle and MCP call-token integration

**Files:**
- Modify: `device/plugin-host/src/host.rs`
- Modify: `device/plugin-host/src/session.rs`
- Modify: `device/plugin-host/src/test_support.rs`
- Test: inline host/session tests

**Interfaces:**
- Produces: `LaunchSpec.broker_endpoint`, `broker_token`, `plugin_id`, `capabilities`.
- Produces: MCP `tools/call` params `_meta.summrise_call` containing the opaque call token.
- Consumes: Task 2 `SshProfileStore`, Task 3 broker server, and Task 4 executor.
- Produces: host startup loads the owner-only profile store from the device data directory and passes it to each broker; missing/insecure store disables `ssh.exec` without affecting plugins that did not request it.

- [ ] **Step 1: Write failing lifecycle tests**

Assert: a plugin declaring `ssh.exec` receives broker endpoint/token env; a plugin without it receives none; every `tools/call` gets a single-use call token bound to tool/destructive flag; stop/drop closes the broker; a crashed plugin cannot leave a listener.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host host::tests`
Expected: FAIL because lifecycle wiring does not exist.

- [ ] **Step 3: Wire broker startup into plugin launch**

Bind before spawn, inject env, close after child exit. Preserve existing test launchers with a no-op broker.

- [ ] **Step 4: Issue call tokens at the MCP dispatch seam**

Use the already-computed destructive decision; do not let the plugin choose it.

- [ ] **Step 5: Run host/session tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add device/plugin-host/src/host.rs device/plugin-host/src/session.rs device/plugin-host/src/test_support.rs
git commit -m "feat(plugins): bind broker lifecycle to MCP calls"
```

### Task 6: Rust Plugin SDK

**Files:**
- Create: `device/plugin-sdk/Cargo.toml`
- Create: `device/plugin-sdk/src/lib.rs`
- Create: `device/plugin-sdk/src/broker.rs`
- Create: `device/plugin-sdk/tests/broker.rs`
- Modify: `device/Cargo.toml`

**Interfaces:**
- Produces: `PluginSdk::from_env() -> Result<Self, SdkError>`.
- Produces: `PluginSdk::ssh_exec(&self, call_token: &str, request: SshExecRequest) -> Result<SshExecResponse, SdkError>`.
- Produces: `call_token_from_meta(meta: &Value) -> Result<&str, SdkError>`.

- [ ] **Step 1: Write failing SDK tests against a fake broker**

Assert: missing env is typed; call token is required; response schema is closed; broker refusal is preserved; oversized/malformed response fails closed; no endpoint/token is printed in errors.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-sdk`
Expected: FAIL because crate does not exist.

- [ ] **Step 3: Implement SDK client and add workspace member**

Use the same newline-JSON framing as Task 3. The SDK has no SSH dependencies.

- [ ] **Step 4: Run SDK tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-sdk`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/plugin-sdk device/Cargo.toml
git commit -m "feat(plugins): add Rust capability broker SDK"
```

### Task 7: Documentation, audit, and full verification

**Files:**
- Modify: `docs/PLUGINS.md`
- Modify: `device/plugin-host/src/broker.rs`
- Test: existing plugin-host/core/SDK suites

**Interfaces:**
- Produces: documented manifest/profile/grant examples with no secrets.
- Produces: broker audit records containing plugin id, profile id, command class, outcome, duration, and truncation only.

- [ ] **Step 1: Add failing audit-shape test**

Assert: broker success/refusal records omit argv values, key paths, host paths, environment, and tokens.

- [ ] **Step 2: Run test to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-plugin-host broker::tests::audit`
Expected: FAIL because audit projection is absent.

- [ ] **Step 3: Implement safe audit projection and documentation**

Record through the existing plugin-host log/bus seam. Document that the broker is not an OS sandbox.

- [ ] **Step 4: Run full relevant verification**

Run:

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-core -p summrise-plugin-host -p summrise-plugin-sdk
PATH=/home/zss/.cargo/bin:$PATH cargo fmt --check
PATH=/home/zss/.cargo/bin:$PATH cargo clippy -p summrise-plugin-host -p summrise-plugin-sdk --all-targets -- -D warnings
```

Expected: all PASS.

- [ ] **Step 5: Commit**

```bash
git add docs/PLUGINS.md device/plugin-host/src/broker.rs
git commit -m "docs: document SSH capability broker and safe audit"
```

## Plan Completion

Task 7 leaves a independently testable broker: manifests can request `ssh.exec`, profiles/grants are owner-only, MCP call consent is bound into each request, SSH execution is bounded/pinned, and the Rust SDK is ready for Kiln. No Kiln product code is part of this plan.
