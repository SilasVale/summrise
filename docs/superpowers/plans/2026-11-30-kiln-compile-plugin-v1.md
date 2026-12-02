# Kiln Compile Plugin V1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build an optional Rust Summrise plugin that compiles on a remote Linux host through the SSH capability broker, with durable jobs, bounded logs, cancellation, and immutable verified artifacts.

**Architecture:** `kiln-plugin` speaks MCP on the Summrise device and calls a remote `kiln` CLI only through `summrise-plugin-sdk`; the CLI owns project config, approved scripts, detached jobs, logs, cancellation, and artifact copies.

**Tech Stack:** Rust 2021, tokio, serde/serde_json, sha2, glob/walkdir, Summrise Plugin SDK, MCP `2025-06-18` over stdio.

**Spec:** `docs/superpowers/specs/2026-11-30-kiln-compile-plugin-design.md`

**Dependency:** Complete `docs/superpowers/plans/2026-11-30-plugin-ssh-broker-v1.md` first.

## Global Constraints

- New runtime, domain, policy, API, and acceptance logic is Rust.
- `kiln-plugin` has no SSH implementation or credential storage; every remote call uses `PluginSdk::ssh_exec`.
- No arbitrary shell, environment passthrough, profile detail, key path, host path, or secret is exposed through MCP.
- V1 tools are exactly `kiln.projects`, `kiln.preflight`, `kiln.build.start`, `kiln.job.status`, `kiln.job.logs`, `kiln.job.cancel`, `kiln.artifacts`.
- `build.start` and `job.cancel` are destructive; all other tools are read-only.
- `build.start` always gates on preflight and uses a caller/plugin-generated `request_id` for idempotency.
- Unknown job/process/artifact state is never reported as success.
- V1 returns artifact metadata only; bytes remain in immutable job-owned copies on the work host.
- Task 8 is a real deployment/canary: pause for explicit operator confirmation of target, version, permissions, and rollback before changing `DESKTOP-84T3LIN` or the work host.

## Review Focus

- A valid-shaped remote response for the wrong project/job/path must fail closed, not render success.
- A lost start acknowledgement retried with the same `request_id` must return the same job, never start a duplicate.
- A read-only MCP call must never reach a destructive broker argv; a destructive call without consent must stop before SSH.
- A build that exits 0 but produces no configured artifact must fail unless `allow_empty_artifacts` is explicitly true.
- Logs/errors containing token-shaped text, private keys, or configured secret env values must be redacted and bounded before MCP output.

---

### Task 1: Kiln crate, closed contracts, and configuration validation

**Files:**
- Create: `device/kiln/Cargo.toml`
- Create: `device/kiln/src/lib.rs`
- Create: `device/kiln/src/config.rs`
- Create: `device/kiln/tests/config.rs`
- Modify: `device/Cargo.toml`

**Interfaces:**
- Produces: `DeviceConfig { profile, projects: BTreeMap<String, DeviceProjectPolicy> }`.
- Produces: `DeviceProjectPolicy { packages: Vec<String>, allow_full_build: bool }`.
- Produces: `WorkConfig { version, projects: BTreeMap<String, ProjectConfig> }`.
- Produces: `ProjectConfig { root, preflight_script, build_script, package_mode, allowed_packages, artifact_globs, env_file, allow_empty_artifacts }`.
- Produces: `ConfigError` with safe messages.

- [ ] **Step 1: Write failing config tests**

Assert: unknown version/fields fail; project ids are bounded and unique; script paths are relative and normalize without `..`; package/full-build policy is explicit; artifact globs stay under project root; missing env file fails when referenced; errors contain no absolute root/secret value.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test config`
Expected: FAIL because crate/contracts do not exist.

- [ ] **Step 3: Implement contracts and validation**

Add the workspace member and shared types. Keep parsing pure; filesystem canonicalization is tested separately in Task 2.

- [ ] **Step 4: Run config tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test config`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/kiln device/Cargo.toml
git commit -m "feat(kiln): add closed compile plugin contracts"
```

### Task 2: CLI projects and preflight script adapter

**Files:**
- Create: `device/kiln/src/bin/kiln.rs`
- Create: `device/kiln/src/cli.rs`
- Create: `device/kiln/src/scripts.rs`
- Create: `device/kiln/tests/preflight.rs`

**Interfaces:**
- Produces: `run_projects(config: &WorkConfig) -> CliResult<Vec<ProjectSummary>>`.
- Produces: `run_preflight(config: &WorkConfig, project: &str) -> CliResult<PreflightReport>`.
- Produces: `PreflightReport { ok, checks: Vec<Check>, drift: Drift }`.
- Consumes: Task 1 config.

- [ ] **Step 1: Write failing CLI tests**

Assert: `projects list` returns only configured ids and safe summaries; unknown project is refused; preflight argv is exact; valid JSON/exit 0 maps to report; exit 2/3/invalid JSON/missing fields fail closed; script symlink escape is refused; secret env values never appear.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test preflight`
Expected: FAIL because CLI/script adapter does not exist.

- [ ] **Step 3: Implement CLI parsing and preflight execution**

Use fixed argv and the minimal environment from Task 1. No shell. Validate canonical script path inside canonical project root before spawn.

- [ ] **Step 4: Run preflight tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test preflight`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/kiln/src/bin/kiln.rs device/kiln/src/cli.rs device/kiln/src/scripts.rs device/kiln/tests/preflight.rs
git commit -m "feat(kiln): add project listing and typed preflight"
```

### Task 3: Durable job store, idempotency, and locking

**Files:**
- Create: `device/kiln/src/jobs.rs`
- Create: `device/kiln/tests/jobs.rs`

**Interfaces:**
- Produces: `JobStore { root: PathBuf }`.
- Produces: `JobStore::create(request_id, project, args) -> Result<JobRecord, JobError>`.
- Produces: `JobStore::get_by_request(request_id)`, `get(job_id)`, `transition`, `reconcile_running`.
- Produces: `JobRecord { job_id, request_id, project, normalized_args_hash, state, created_at, started_at?, finished_at?, exit_code?, summary }`.
- Produces: `enum JobState { Queued, Running, Succeeded, Failed, Cancelled, Unknown }`.

- [ ] **Step 1: Write failing job-store tests**

Assert: same request id + same args returns same job; conflicting args refuse; torn record fails closed; atomic create survives restart; per-project lock contention returns `busy` with current job; stale running record becomes `unknown`; job ids are opaque and bounded.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test jobs`
Expected: FAIL because job store does not exist.

- [ ] **Step 3: Implement atomic JSON records and lock files**

Use owner-only directories, atomic rename, and pid/start-time reconciliation. V1 has no durable queue.

- [ ] **Step 4: Run job tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test jobs`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/kiln/src/jobs.rs device/kiln/tests/jobs.rs
git commit -m "feat(kiln): add durable idempotent build jobs"
```

### Task 4: Build execution, logs, status, and cancellation

**Files:**
- Create: `device/kiln/src/build.rs`
- Create: `device/kiln/src/logs.rs`
- Modify: `device/kiln/src/bin/kiln.rs`
- Create: `device/kiln/tests/build.rs`

**Interfaces:**
- Produces: `start_build(store, config, project, package, jobs, request_id) -> CliResult<JobRecord>`.
- Produces: `job_status(store, job_id)`, `job_logs(store, job_id, cursor, limit)`, `cancel_job(store, job_id)`.
- Produces: `LogPage { rows, next_cursor, truncated }`.

- [ ] **Step 1: Write failing build tests with controlled scripts**

Assert: start returns only after durable record and detached process; exit 0 + valid finished event reaches succeeded; nonzero/missing final event fails/unknown; log cursor is stable and capped; cancel is idempotent and signals process group; secret-shaped log text is redacted; unknown job is refused.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test build`
Expected: FAIL because build/log/cancel implementation does not exist.

- [ ] **Step 3: Implement detached execution and log capture**

Use a new process group, fixed argv/environment, append-only log, and atomic job transitions. `build.start` runs preflight first and creates no job on preflight failure.

- [ ] **Step 4: Implement status/log/cancel CLI commands**

Bound logs to 64 KiB default/256 KiB hard cap. Cancel reports cancelled only after the process group is gone.

- [ ] **Step 5: Run build tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test build`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add device/kiln/src/build.rs device/kiln/src/logs.rs device/kiln/src/bin/kiln.rs device/kiln/tests/build.rs
git commit -m "feat(kiln): run bounded cancellable build jobs"
```

### Task 5: Immutable artifacts and checksums

**Files:**
- Create: `device/kiln/src/artifacts.rs`
- Modify: `device/kiln/src/build.rs`
- Create: `device/kiln/tests/artifacts.rs`

**Interfaces:**
- Produces: `collect_artifacts(project: &ProjectConfig, job: &JobRecord) -> Result<ArtifactManifest, ArtifactError>`.
- Produces: `ArtifactManifest { entries: Vec<ArtifactEntry> }`.
- Produces: `ArtifactEntry { relative_path, len, sha256 }`.

- [ ] **Step 1: Write failing artifact tests**

Assert: configured files are copied into job-owned storage; later source mutation does not change bytes/hash; glob escape/symlink escape is refused; over-cap listing refuses; no match fails unless `allow_empty_artifacts`; success cannot be recorded before manifest is durable.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test artifacts`
Expected: FAIL because artifact collector does not exist.

- [ ] **Step 3: Implement immutable copy and SHA-256 manifest**

Copy before final success transition. Store relative paths only.

- [ ] **Step 4: Run artifact tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test artifacts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add device/kiln/src/artifacts.rs device/kiln/src/build.rs device/kiln/tests/artifacts.rs
git commit -m "feat(kiln): preserve verified build artifacts"
```

### Task 6: MCP plugin and broker integration

**Files:**
- Create: `device/kiln/src/bin/kiln-plugin.rs`
- Create: `device/kiln/src/mcp.rs`
- Create: `device/kiln/src/plugin.rs`
- Create: `device/kiln/tests/plugin.rs`
- Modify: `device/kiln/Cargo.toml`

**Interfaces:**
- Consumes: `summrise_plugin_sdk::PluginSdk`, `SshExecRequest`, `SshExecResponse`, `call_token_from_meta`.
- Produces: MCP `initialize`, `ping`, `tools/list`, `tools/call` for the seven Kiln tools.
- Produces: closed MCP schemas and correct read-only/destructive annotations.

- [ ] **Step 1: Write failing plugin tests against a fake SDK/broker**

Assert: tool list is exact; unknown fields fail; each read-only tool maps to the exact CLI argv; `build.start` generates/preserves request id; call token is required; broker refusal maps to safe MCP error; no profile/secret/host path is echoed; output/log/artifact caps are rechecked.

- [ ] **Step 2: Run tests to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test plugin`
Expected: FAIL because MCP plugin does not exist.

- [ ] **Step 3: Implement minimal MCP stdio server**

Protocol `2025-06-18`; stdout JSON only; `ping` returns empty result; tools/list includes annotations; `_meta.summrise_call` is mandatory for tools/call.

- [ ] **Step 4: Implement seven tool handlers using the SDK**

No direct SSH, no shell, no credential/profile access. `build.start`/`job.cancel` are destructive and require the broker's destructive call token.

- [ ] **Step 5: Run plugin tests**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln --test plugin`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add device/kiln/src/bin/kiln-plugin.rs device/kiln/src/mcp.rs device/kiln/src/plugin.rs device/kiln/tests/plugin.rs device/kiln/Cargo.toml
git commit -m "feat(kiln): expose compile jobs through Summrise MCP"
```

### Task 7: Example plugin, operator docs, and full local gate

**Files:**
- Create: `examples/plugins/kiln/plugin.json`
- Create: `examples/plugins/kiln/device-config.example.json`
- Create: `examples/plugins/kiln/work-config.example.json`
- Create: `examples/plugins/kiln/README.md`
- Modify: `docs/PLUGINS.md`

**Interfaces:**
- Produces: installable example with namespace `kiln`, capability `ssh.exec`, and no secrets.

- [ ] **Step 1: Add example validation test**

Assert: manifest parses; capability is exactly `ssh.exec`; examples contain no password/token/private key/host credential.

- [ ] **Step 2: Run test to verify RED**

Run: `PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln examples_are_secret_free`
Expected: FAIL because example validation does not exist.

- [ ] **Step 3: Write examples and operator documentation**

Document profile/grant provisioning, build-script JSON contract, retention, rollback, and that work DSH keeps only `mcp_summrise`.

- [ ] **Step 4: Run full local verification**

Run:

```bash
PATH=/home/zss/.cargo/bin:$PATH cargo test -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host
PATH=/home/zss/.cargo/bin:$PATH cargo fmt --check
PATH=/home/zss/.cargo/bin:$PATH cargo clippy -p summrise-kiln -p summrise-plugin-sdk -p summrise-plugin-host --all-targets -- -D warnings
```

Expected: all PASS.

- [ ] **Step 5: Commit**

```bash
git add examples/plugins/kiln docs/PLUGINS.md device/kiln/tests
git commit -m "docs(kiln): add optional plugin examples and operator guide"
```

### Task 8: Latest-device and work-host canary acceptance

**Files:**
- Create: `docs/superpowers/evidence/2026-11-30-kiln-canary.md`
- Create: `docs/superpowers/evidence/2026-11-30-kiln-canary-results.json`

**Interfaces:**
- Consumes: built Linux `kiln`, Windows `kiln-plugin.exe`, latest verified `summrise-device`, owner-only `work-build` SSH profile/grant.

- [ ] **Step 1: Record preflight and rollback facts**

Record device version/sha, work host identity, profile grant, project/package, artifact destination, and the retained `2.0.21` rollback path before changing the device.

- [ ] **Step 2: Verify latest-device plugin lifecycle**

Run `plugins.inspect/add/list/tools`; require exact seven tools and correct annotations. Verify read-only calls without destructive consent and build/cancel refusal without consent.

- [ ] **Step 3: Run work-host compile smoke**

Run `kiln.projects`, `kiln.preflight`, one small package build, status, paginated logs, artifacts + SHA-256. Require durable job id and immutable artifact copy.

- [ ] **Step 4: Exercise cancellation and reconnect**

Start a controlled long job, cancel it, disconnect/reconnect the plugin, and verify state/logs remain truthful. Retry a lost-ack scenario with the same request id and prove no duplicate job.

- [ ] **Step 5: Record evidence and ruling**

Write command outputs, commit SHA, job ids, artifact hashes, failures, and rollback result to the canary files. No success claim without raw evidence.

- [ ] **Step 6: Commit**

```bash
git add docs/superpowers/evidence/2026-11-30-kiln-canary.md docs/superpowers/evidence/2026-11-30-kiln-canary-results.json
git commit -m "test(kiln): record device and work-host canary acceptance"
```

## Plan Completion

Task 8 leaves a working optional Kiln plugin on the chosen device, a Linux CLI on the work host, one `mcp_summrise` entry point, and retained evidence for jobs, logs, cancellation, idempotency, artifacts, consent, and rollback.
