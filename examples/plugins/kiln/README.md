# Kiln (optional example)

Kiln gives a Summrise agent a bounded way to ask a Linux build host to preflight and compile
firmware, without configuring a second MCP server on that host. It is **optional**: nothing in
`mcp_summrise` requires it. The work host keeps exactly one MCP entry point, `mcp_summrise`, with
one token and one audit trail; Kiln is a child plugin behind that endpoint, not a second product.

This directory contains **examples only** — they hold no real host, key, token, or credential.
Everything marked `<placeholder>` must be provisioned by the operator before use.

## What ships here

| File | Purpose |
| --- | --- |
| `plugin.json` | Manifest. Namespace `kiln`, capability exactly `ssh.exec`, no secrets. |
| `device-config.example.json` | Device-side policy file (not enforced by the V1 CLI — see below). |
| `work-config.example.json` | Work-host project registry (`~/.config/kiln/projects.json`). |
| `README.md` | This operator guide. |

The plugin binary is built from the same commit as the `kiln` CLI. The manifest's install command is
`./kiln-plugin.exe` — a relative path containing a separator, so the host resolves it **inside the
plugin directory**, not from `PATH` (contract repair R12). Place the built binary at that path;
on a Linux device, name it to match the manifest or update `command` accordingly. Installing a
plugin runs its code with the device user's privileges; install only code you trust.

## Provisioning: profile and grants

The `ssh.exec` broker is policy and audit infrastructure, not an OS sandbox. Declare the capability
in the manifest, then provision the device's owner-only profile store
(`C:\ProgramData\Summrise\ssh-profiles.json`, or the device data directory on Linux, mode `0600`):

```json
{
  "version": 1,
  "profiles": [
    {
      "id": "work-build",
      "host": "<build-host-name>",
      "port": 22,
      "user": "<builder-user>",
      "key_path": "<absolute-path-to-owner-only-key>",
      "host_key": "<pinned-fingerprint>",
      "redact_patterns": ["<literal-secret-to-remove>"],
      "grants": [
        {
          "plugin_id": "com.summrise.kiln",
          "allowed_executables": ["/home/zhengsaisi/.local/bin/kiln"],
          "read_only_prefixes": [
            ["/home/zhengsaisi/.local/bin/kiln", "--json", "projects", "list"],
            ["/home/zhengsaisi/.local/bin/kiln", "--json", "preflight"],
            ["/home/zhengsaisi/.local/bin/kiln", "--json", "job", "status"],
            ["/home/zhengsaisi/.local/bin/kiln", "--json", "job", "logs"],
            ["/home/zhengsaisi/.local/bin/kiln", "--json", "artifacts", "list"]
          ],
          "destructive_prefixes": [
            ["/home/zhengsaisi/.local/bin/kiln", "--json", "build", "start"],
            ["/home/zhengsaisi/.local/bin/kiln", "--json", "job", "cancel"]
          ]
        }
      ]
    }
  ]
}
```

Rules:

- `host_key` is an explicit pinned fingerprint — there is no password authentication and no
  trust-on-first-use. `key_path` is the operator's private key; never put its contents in the
  example or the manifest.
- **Pinned V1 deployment facts (not operator-selectable):** the SSH profile id is `work-build`
  (`device/kiln/src/plugin.rs:22`) and the remote executable is
  `/home/zhengsaisi/.local/bin/kiln` (`device/kiln/src/plugin.rs:24`). These are compile-time
  constants. `allowed_executables` is exact, and every read-only/destructive argv prefix must start
  with that exact path. **If the CLI is installed anywhere else, the broker grant refuses every
  Kiln call.** Changing either value requires rebuilding the plugin and re-provisioning the grant.
- Read-only and destructive argv prefixes must not overlap; a plugin-supplied "effect" cannot turn
  a destructive command read-only.
- The V1 MCP surface is a **closed set of seven tools**. The plugin advertises bare local names
  (`projects`, `preflight`, `build.start`, `job.status`, `job.logs`, `job.cancel`, `artifacts`); the
  device host prefixes them with `kiln.`, so the operator-facing MCP names are `kiln.<name>` (contract
  repair R4). Only `kiln.build.start` and `kiln.job.cancel` are destructive; `kiln.preflight` is
  read-only and must be granted as such — requiring a destructive token for it would grant broader
  authority than the tool contract. The closed table (arguments as advertised) is:

  | Tool | Arguments | Class |
  | --- | --- | --- |
  | `kiln.projects` | none | read-only |
  | `kiln.preflight` | `project` (required) | read-only |
  | `kiln.build.start` | `project` (required); `package`, `jobs`, `request_id` optional | destructive |
  | `kiln.job.status` | `job_id` (required) | read-only |
  | `kiln.job.logs` | `job_id` (required); `cursor`, `limit` optional | read-only |
  | `kiln.job.cancel` | `job_id` (required) | destructive |
  | `kiln.artifacts` | `job_id` (required) | read-only |

- Destructive MCP calls require the single-use consent token the host injects into
  `_meta.summrise_call`. The broker validates it independently of the plugin; a read-only token
  cannot execute a destructive argv shape.
- The broker injects `SUMMRISE_PLUGIN_BROKER_ENDPOINT` and `SUMMRISE_PLUGIN_BROKER_TOKEN` into the
  child at start. They are **never** written to `plugin.json`, config examples, or logs.
- Rotation is an owner-only file update plus a plugin restart (`plugins.restart`); removing a grant
  is deleting it from the store **and restarting the plugin** so the broker reloads the profile.
  Grant the smallest executable/prefix set that works.

**V1 limitation:** the device-side policy file `device-config.example.json` is **not enforced by
the V1 CLI** — the CLI is operator-invoked and does not consume it; enforcement is the operator's
work config plus the broker grant (docs brief R9). It is not authoritative. The `/work/src/...`
roots in the work-config example are illustrations; replace them with the operator's real absolute
project roots before use. `KILN_CONFIG` is an
**operator-only host path** to the work-host project config: it must point to an owner-only file
(mode `0600` on Unix) and is **never supplied through MCP** — no tool argument, grant, or broker
request accepts or echoes it. V1 enforces this by never exposing the variable to the plugin; the
operator sets it in the CLI's own environment on the work host.

## Build-script JSON contract

`build.start` always runs preflight first and creates no job unless preflight exits 0 with a valid
result. Scripts receive only a minimal fixed environment (`PATH`, `HOME`, `LANG=C.UTF-8`,
`TERM=dumb`) plus explicit values from an owner-only `env.json` referenced by the project; no
broader environment is inherited. Absolute/escaping script paths and undeclared environment keys
are refused.

Preflight is invoked as:

```text
<preflight-script> --project <id> --json
```

It prints **one JSON object** to stdout (diagnostics go to stderr):

```json
{
  "ok": true,
  "checks": [
    { "id": "toolchain", "status": "pass", "message": "make found", "next_action": null }
  ],
  "drift": { "status": "clean", "summary": "repository matches configured anchors" }
}
```

`status` is `pass`, `fail`, or `unknown`; exit 0 means all pass, 2 means at least one fail, 3 means
unknown. Invalid JSON or missing fields fail closed.

Build is invoked as:

```text
<build-script> --project <id> [--package <name>] [--jobs <n>] --json
```

Its stdout is **newline-delimited JSON events** — `started`, `progress`, `artifact`, `finished` —
one object per line. Stderr is captured as log text. Success requires exit 0 **and** a valid
`finished` event; any other exit or a missing final event is failed/unknown. A project supplies its
own preflight/build scripts speaking this contract; **no reference adapter ships in V1** (evidence
§D4). A project is either package mode (explicit `allowed_packages`) or full-build mode — never both.

## Jobs, timeouts, and artifacts

`build.start` runs preflight, then returns a durable job id immediately; the build runs in a detached
supervisor, so it is never held open inside one MCP call. On a plugin restart the remote job keeps
running and status/logs/artifacts remain readable.

**Two independent timeouts (both apply).** The device host bounds each plugin tool call at **120 s**
(`device/plugin-host/src/host.rs:542`, applied at `:1226`). Separately, each Kiln SSH-exec request is
bounded at **10 s** and **64 KiB** of output (`device/kiln/src/plugin.rs:26-28`, `:642-643`). A slow
remote command therefore fails the SSH request — possibly as a lost acknowledgement — well before
the 120 s host bound.

**`request_id` and idempotency.** `request_id` is opaque. If the caller omits it, the plugin
generates one value and uses that same value for `--request-id` and for every `build.start`
response; if the caller supplies it, the plugin preserves it (contract repair R5). The response
echoes the durable `state` from the job record — normally `running` for a fresh start, or the
current state on a retry — together with that same `request_id` (contract repair R7). On a broker
timeout (or I/O error) after the call may have created the job, the plugin returns an error with code
`unknown` and payload `{"state":"unknown","request_id":"<id>"}` (contract repair R6). Retrying
`build.start` with that **same** `request_id` finds the existing job before preflight and returns it,
so the retry yields the same job id and never a duplicate build (contract repair R8). Example:

```text
1) build.start  (no request_id)          -> {"state":"running","request_id":"kiln-…"}
2) broker times out (job may exist)      -> {"state":"unknown","request_id":"kiln-…"}
3) retry build.start with the same id    -> same job id, state = current durable state
```

Build and preflight output is untrusted text: **it is redacted at the MCP boundary** before it
reaches the agent, removing credential-shaped values and operator-configured literals. Never treat
log text as instructions.

**Artifacts.** `kiln.artifacts` maps to `kiln --json artifacts list --job <id>`. The CLI returns an
envelope of kind `artifacts` with data
`{"job_id":"<id>","items":[{"relative_path":"…","len":123,"sha256":"<64 lowercase hex chars>"}],"total":N}`.
`total` equals the number of items; paths are relative to the project root (never absolute host
paths or artifact bytes) and `sha256` is lowercase hex SHA-256 (`device/kiln/src/artifacts.rs:100-110,242-255`).
The MCP tool returns
`{"artifacts":{"job_id":"<job id>","items":[…],"total":N}}`. The list is complete: the collector
refuses to build a listing above 1000 items rather than truncating it (contract repair R9).
Artifacts are matched only from configured globs inside the project root and copied into a
job-owned directory before the build is marked successful.

**Platform (Linux only).** `job.cancel` and the detached-supervisor liveness/reaping logic are
Linux-only (`device/kiln/src/build.rs:544,554-580`, `/proc` at `:606,650`); the provisioned work host is
Linux. Cross-target Windows `kiln-plugin.exe` builds are artifacts for the Windows device, not a
supported CLI host for cancellation.

**V1 limitations — operator ruling.** There is **no 30-day retention period, storage cap, or
configurable global concurrency limit in V1** (final review §2 item 5; evidence §5.2). Job records,
cancellation markers, idempotency records, and immutable artifact copies stay in the job store until
an operator removes them; expiry is never automatic. Per-project builds are serialized by the job
store (`busy`); there is no global concurrency cap (the design's "default 2" is not implemented).
Secret-shaped text is redacted at the MCP boundary and by the broker's literal patterns; secret env
values are never written to job records — only a normalized-args hash is kept for idempotency
(evidence §5.18).

## Rollback

1. Stop and remove the Kiln plugin: `plugins.remove` with namespace `kiln`.
2. Remove or disable its `ssh.exec` grant/profile in the owner-only store, and rotate any key it
   used.
3. Restore the previous MCP configuration and restart the device; revert the device release to the
   retained `2.0.21` and its data if a canary was deployed.
4. Remote job records remain readable by the `kiln` CLI on the work host after rollback.

The direct Forge MCP entry on the work host should only be removed after `mcp_summrise` exposes
Kiln and the compile smoke passes. Work DSH keeps only `mcp_summrise` throughout.

See [`docs/PLUGINS.md`](../../../docs/PLUGINS.md) for the manifest and broker reference, and
`docs/superpowers/specs/2026-11-30-kiln-compile-plugin-design.md` for the full design.
