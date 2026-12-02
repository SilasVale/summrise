# Kiln Optional Compile Plugin + SSH Capability Broker V1 — Design

- **Date:** 2026-11-30
- **Status:** proposed
- **Owner call:** name the Summrise-owned Forge replacement **Kiln**; keep it optional and install it only on trusted build-control devices.

## Intent

Give a Summrise agent a safe, auditable way to compile firmware on a remote Linux build host without configuring a second MCP server on that host. The operator keeps one MCP entry point (`mcp_summrise`), one token, one audit trail, and one plugin lifecycle. Compilation still runs where the source tree, feeds, toolchain, and artifacts already live.

Kiln is also the first consumer of a minimal plugin capability API: a host-mediated `ssh.exec` broker. Kiln must not implement its own SSH credential storage, host-key policy, or audit path.

Success means: an operator can ask for a package or full build, receive a job id immediately, inspect bounded logs, cancel, and verify artifacts without guessing whether an unknown state is success.

## Goals

- One architecture: a Rust MCP plugin on the Summrise device and a Rust CLI executor on the work build host.
- The plugin reaches the executor only through Summrise's capability broker.
- V1 compiles: project discovery, preflight, package/full build, persistent jobs, paginated logs, cancellation, and artifact checksums.
- Summrise owns authorization, destructive consent, SSH profiles/host-key pinning, audit attribution, and plugin health.
- Kiln owns typed MCP/CLI contracts, project/package allowlists, job state, log bounds, redaction, and artifact integrity.
- No secrets or build-tree paths are copied to Windows.

## Non-goals

- TAPD, board control, arbitrary SSH shell, commit/merge/quilt, clean, or firmware deployment in V1.
- A remote MCP server, web UI, marketplace, or per-device bundled Forge.
- Running OpenWrt builds natively on Windows.
- Exposing terminal/browser/files through the broker in V1; only `ssh.exec` is implemented.
- Reimplementing every project-specific build stage in Rust. V1 runs an operator-approved build script at the execution boundary; orchestration, policy, jobs, and reporting remain Rust.

## Anti-goals

- A tool call that returns before a durable job record exists.
- Treating a lost SSH connection, missing final job record, or ambiguous process exit as success.
- Exposing arbitrary commands, absolute host paths, environment values, credentials, or unbounded logs through MCP.
- Letting a plugin supply SSH keys, passwords, host-key overrides, or raw shell strings.
- Making work-host DSH configure anything besides `mcp_summrise`.

## Constraints

- Summrise plugins are child processes speaking MCP `2025-06-18` over stdio; installation runs code with machine privileges.
- The installed `DESKTOP-84T3LIN` build is `2.0.21`; implementation targets and verifies the latest `summrise-device` code before canary deployment.
- Existing SSH sessions are ephemeral and accept per-call host/key arguments. Broker V1 therefore adds an owner-only persisted **SSH profile** store; it does not expose those per-call arguments to plugins.
- Plugin tool calls are bounded at 120 seconds, so `build.start` returns a durable job id quickly rather than holding the call open.
- Rust owns new runtime, domain, control, policy, API, and acceptance logic. Existing shell/build tools remain external execution boundaries.

## Approaches considered

### A. Native private Forge plugin

Add Summrise manifest/ping/annotations directly to the private Forge repository.

- **Tradeoff:** fastest feature parity, but inherits mixed read/write tools, plaintext credential configuration, board duplication, and a second release chain.

### B. Remote Kiln MCP server over SSH stdio

Run Kiln MCP on the work host and register an SSH command as the device plugin.

- **Tradeoff:** one binary, but plugin health depends on a long-lived SSH MCP session and work still runs an MCP server.

### C. Device MCP plugin + broker + work CLI (chosen)

DESKTOP runs `kiln-plugin`; a Summrise broker mediates `ssh.exec`; work runs `kiln` CLI. Jobs outlive SSH calls and plugin restarts.

- **Why chosen:** work has no MCP configuration, SSH credentials/pinning stay in Summrise, the device gets structured policy/audit, and Kiln does not duplicate SSH.

## Architecture

```text
work DSH
  └─ mcp_summrise
       └─ DESKTOP-84T3LIN / latest summrise-device
            └─ kiln plugin (Rust MCP stdio)
                 └─ Rust Plugin SDK
                      └─ per-plugin capability broker
                           └─ ssh.exec (profile + argv + policy)
                                └─ work host / kiln CLI (Rust)
                                     └─ approved build script
                                          └─ feeds / make / rsync / git
```

## Components and repository shape

### Summrise host additions

- `device/plugin-sdk` — Rust client for the per-plugin broker channel and closed capability contracts.
- `device/plugin-host` — creates a per-plugin broker endpoint, authenticates the plugin, evaluates capability policy, and records broker calls.
- `device/core` — extends `PluginManifest` with optional `capabilities`; V1 accepts only `ssh.exec`.
- SSH profile store — `C:\ProgramData\Summrise\ssh-profiles.json`, owner-only ACL; Linux equivalent under the device data directory for tests.
- Broker transport — Windows named pipe; Unix socket in tests/Linux. No network listener.

A manifest without `capabilities` remains valid and receives no broker authority.

### Kiln crate

Add one workspace crate, `device/kiln`, with two binaries and a shared library:

- `kiln` — Linux CLI executor and job owner.
- `kiln-plugin` — MCP server; uses `summrise-plugin-sdk` for every remote call.
- library target — closed JSON contracts, config validation, policy helpers, redaction, job-state types, and tests.

Add `examples/plugins/kiln/` with a manifest and non-secret configuration example.

## Plugin capability broker V1

### Manifest

```json
{
  "id": "com.summrise.kiln",
  "namespace": "kiln",
  "name": "Kiln",
  "version": "0.1.0",
  "command": ["kiln-plugin.exe"],
  "capabilities": ["ssh.exec"]
}
```

Unknown capability names are refused. The host injects `SUMMRISE_PLUGIN_BROKER_ENDPOINT` and a random `SUMMRISE_PLUGIN_BROKER_TOKEN`; neither is written to the manifest or logs.

### SSH profiles

An operator creates a profile such as `work-build` containing host, port, user, private-key path, an explicit pinned host-key fingerprint, and plugin grants. No password or trust-on-first-use is supported in V1. The profile is owner-only and never returned to the plugin.

Each grant names:

- plugin id;
- allowed remote executable prefixes;
- read-only subcommand/argument shapes;
- destructive subcommand/argument shapes;
- output/timeout caps.

The manifest's `capabilities: ["ssh.exec"]` only says the plugin understands the broker; it does not grant every profile. The broker requires a matching plugin-id grant and validates the actual argv against it. A plugin-provided `effect` is only a request; it cannot downgrade a destructive command. Profiles/grants are operator-provisioned in V1; rotation is an owner-only file update plus plugin restart, and removal is deleting the grant.

### `ssh.exec` contract

```json
{
  "profile": "work-build",
  "argv": ["/home/zhengsaisi/.local/bin/kiln", "--json", "job", "status", "--job", "..."],
  "timeout_ms": 10000,
  "max_output_bytes": 65536
}
```

Response: typed `ok/kind`, bounded stdout/stderr, exit code, duration, and truncation flags. Raw OS errors, key paths, host paths, and environment values are not echoed.

The plugin host adds an opaque, call-scoped `_meta.summrise_call` token to each MCP `tools/call` before forwarding it. The SDK passes that token to the broker. The token binds plugin id, MCP tool name, and whether destructive consent was granted; it is single-use and expires with the call. The broker validates it independently of the plugin's requested effect. A read-only token cannot execute a destructive argv shape, and a destructive token is required for `build.start`/`job.cancel`.

The broker uses Summrise's existing `russh` stack and the profile's explicit host-key pin, and records the plugin id/profile/command policy result in the same audit path as device work.

## Kiln MCP surface

All schemas are closed objects. Unknown fields fail before the broker.

| Tool | Hint | Input | Output |
| --- | --- | --- | --- |
| `kiln.projects` | read-only | `{}` | project id, display name, root-present, package-mode |
| `kiln.preflight` | read-only | `{project}` | typed checks, drift summary, next action |
| `kiln.build.start` | destructive | `{project, package?, jobs?, request_id?}` | `{job_id, request_id, state:"queued"}` |
| `kiln.job.status` | read-only | `{job_id}` | state, timestamps, final exit code, bounded summary |
| `kiln.job.logs` | read-only | `{job_id, cursor?, limit?}` | bounded rows, next cursor, truncated flag |
| `kiln.job.cancel` | destructive | `{job_id}` | accepted/already-final state |
| `kiln.artifacts` | read-only | `{job_id}` | relative paths, sizes, SHA-256, truncated flag |

The plugin never exposes `board`, arbitrary command, environment override, raw SSH, or profile details.

## Kiln CLI protocol

Newline-delimited JSON, one request/response per broker `ssh.exec`. Stdout is protocol JSON only; diagnostics go to stderr.

```text
kiln --json projects list
kiln --json preflight --project <id>
kiln --json build start --project <id> [--package <name>] [--jobs <n>] --request-id <id>
kiln --json job status --job <id>
kiln --json job logs --job <id> [--cursor <n>] [--limit <n>]
kiln --json job cancel --job <id>
kiln --json artifacts list --job <id>
```

Every response has `ok`, a closed `kind` vocabulary, a safe message, and typed data. OS errors map to stable codes; stderr and host paths are not echoed.

## Work configuration

`~/.config/kiln/projects.json` and `~/.local/share/kiln/`, mode `0600`/`0700`:

- Project id, canonical project root, approved preflight/build script paths relative to that root, working directory, package-mode flag, explicit allowed package names, artifact globs, and environment allowlist.
- Persistent job records, logs, cancellation markers, immutable job-owned artifact copies, and artifact manifests.

The device-side Kiln config is authoritative for which projects/packages/actions an Agent may request; the work config is authoritative for actual roots/scripts and must independently agree. Unknown or mismatched entries fail closed. V1 has no auto-sync; the operator versions both configs.

Scripts receive only a minimal fixed environment (`PATH`, `HOME`, `LANG=C.UTF-8`, `TERM=dumb`) plus explicit values from an owner-only `env.json` referenced by the project. No broader environment is inherited. Secret values are redacted; job records retain key names and value hashes only.

The CLI rejects absolute/escaping script paths, symlinks that leave the project root, unknown projects/packages, and undeclared environment keys.

## Approved script contract

`build.start` always runs preflight first and creates no job unless preflight exits 0 with a valid result.

Preflight argv:

```text
<preflight-script> --project <id> --json
```

Preflight stdout is one JSON object:

```json
{
  "ok": true,
  "checks": [
    {"id": "toolchain", "status": "pass", "message": "make found", "next_action": null}
  ],
  "drift": {"status": "clean", "summary": "repository matches configured anchors"}
}
```

`status` is `pass|fail|unknown`; exit 0 means all pass, 2 means at least one fail, 3 means unknown. Invalid JSON or missing fields fail closed.

Build argv:

```text
<build-script> --project <id> [--package <name>] [--jobs <n>] --json
```

Build stdout is newline-delimited JSON events: `started`, `progress`, `artifact`, `finished`. Stderr is captured as log text. Exit 0 plus a valid `finished` event is successful; any other exit or missing final event is failed/unknown. V1 includes a reference adapter for the existing pipeline rather than requiring every project to invent a protocol.

## Idempotency and reconciliation

- The plugin generates an opaque UUID `request_id` when the caller omits one and returns it in every start/unknown response.
- The CLI includes `request_id` in the argv and durable job key. Same project + same request_id + same normalized arguments returns the existing job; conflicting arguments are a typed refusal.
- Idempotency records and job metadata are retained for at least 30 days. A retry after a lost acknowledgement therefore resolves to the same job instead of starting a duplicate build.
- If the broker/SSH call times out after remote creation, the plugin returns `unknown` with `request_id`; the caller retries `build.start` with that id to reconcile.

## Job lifecycle

```text
queued → running → succeeded | failed | cancelled
                  └→ unknown (process/final record ambiguous)
```

- `build.start` validates project/package policy and preflight, then attempts a per-project lock. V1 has no durable queue: if the lock is held it returns typed `busy` with the current job id and creates nothing. `queued` exists only between durable record creation and process start.
- After acquiring the lock, it creates `job.json` atomically, starts a detached process group, and only then returns the job id. A configured global concurrency cap (default 2) is enforced the same way.
- The executor writes append-only logs and atomic state transitions. `succeeded` requires exit 0, a valid final event, and an immutable job-owned copy plus SHA-256 manifest for every matched artifact. If no artifact matches, the job fails with `no_artifacts` unless the project explicitly sets `allow_empty_artifacts: true`.
- Missing final record, killed executor, or unverifiable process identity becomes `unknown`, never success.
- `cancel` is idempotent. It records `cancelled` only after the process group is gone; otherwise it reports `unknown` with the evidence.
- On CLI startup, stale `running` records are reconciled against pid/start-time; unverifiable jobs become `unknown`.
- Logs default to 64 KiB and hard-cap at 256 KiB per call. Artifact listings cap at 1000 and refuse rather than truncate silently.

## Build execution boundary

V1 does not accept a shell string. Each project config names an approved preflight script and build script inside its canonical root. Kiln invokes them with fixed argv and a declared environment allowlist. A project may opt into package mode; otherwise only full builds are allowed. The script remains responsible for project-specific feeds/make/rsync/git details; Kiln owns validation, durability, cancellation, capture, redaction, and artifact collection.

Artifacts are collected only from configured glob roots inside the project and copied into the job-owned directory before success. Kiln stores relative paths and SHA-256; it never returns absolute host paths. V1 returns metadata only, not artifact bytes. Job artifacts and idempotency records share the 30-day retention default and a configured storage cap; expiry is explicit, never silent while a job is active.

## Security and privacy

- Broker-mediated SSH only; plugins never receive keys, passwords, profile records, or host-key overrides.
- Per-plugin endpoint/token, owner-only pipe/socket, no network listener.
- Profile argv policy is enforced by the host, not trusted from the plugin.
- Project/package/action allowlist on both device and work host.
- No arbitrary shell, environment passthrough, or script path outside the project.
- Redact credential-shaped values, Authorization headers, private keys, token query parameters, and configured secret environment keys.
- MCP and broker calls are attributable to `kiln.<tool>` and the plugin id in Summrise Activity.
- The broker improves interface, policy, and audit; it does not turn the current privileged plugin process into an OS sandbox.

## Failure semantics

- Broker unavailable/unauthorized/host-key mismatch: typed refusal; no job is created.
- SSH unreachable/auth failure: typed unavailable; no job is created.
- Invalid project/package/action: typed refusal before remote execution.
- Preflight failure: no job; report failed checks and next action.
- Start acknowledgement lost after remote creation: `unknown` with a client-generated request id for reconciliation; never claim queued without a durable record.
- Job crash/lost final record: `unknown`, with logs/artifacts only if independently verified.
- Plugin restart: remote jobs continue; status/logs/artifacts remain available.

## Verification and acceptance

1. **Broker unit/contract tests:** manifest capabilities, endpoint/token auth, profile validation, argv policy, read/destructive classification, audit attribution, output bounds, host-key mismatch, no secret echo.
2. **Kiln Rust tests:** closed schemas, config/path validation, allowlists, redaction, job state machine, cursor bounds, artifact caps, error mapping.
3. **CLI integration tests:** local fake build scripts, detached jobs, restart reconciliation, cancellation, pagination, redaction, checksum verification.
4. **Plugin integration tests:** fake broker and MCP peer; ping, annotations, bounded calls, typed failures, consent interaction.
5. **Latest-device gate:** `plugins.inspect/add/list/tools`; read-only calls without destructive consent; build/cancel refused without consent; broker restart health.
6. **Work-host canary:** `kiln.projects`, `kiln.preflight`, one small package build, status/logs/artifacts, controlled cancel, disconnect/reconnect recovery.
7. **Regression:** existing `summrise-device` and plugin-host Rust suites, fmt, strict Clippy.

## Deployment and rollback

- Build Linux `kiln` and Windows `kiln-plugin.exe` from the same commit.
- Install CLI on work; create the owner-only `work-build` SSH profile and Kiln plugin manifest only on `DESKTOP-84T3LIN`.
- Deploy a verified latest `summrise-device` canary first if required; retain `2.0.21` and its data as rollback.
- Remove the direct Forge MCP entry from work only after `mcp_summrise` exposes Kiln and the compile smoke passes.
- Rollback: stop/remove Kiln plugin, remove/disable its broker capability/profile, restore previous MCP config, restart/revert device. Remote job records remain readable by CLI.

## Left to the builder

- Exact broker framing and connection pooling inside the bounded per-call model.
- Job id/cursor encoding, provided they are opaque, bounded, and restart-stable.
- Project-config migration/versioning, provided unknown versions fail closed.
