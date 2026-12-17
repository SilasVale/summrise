# Release status

> **Current as of the 2026-12-17 pause.** This page replaces the 1,500-line 2.1.0/M6 release manual
> that lived here; the old manual (and `RELEASE-FINALIZE.md`, the release notes and the M6 deploy
> runbooks) is in git history only and must not be run as the 2.2.0 procedure.

## Where the release stands

| Stream | State |
|---|---|
| **2.1.0 canary draft** (`486080015`, tag `v2.1.0`) | **HELD and obsolete.** Never published. Do not publish, finalize or deploy it; its evidence is marked obsolete. |
| **2.2.0 canary** | **Target; not released.** Local-first page, local MCP, desktop shell, light brand and landing are committed on `main` (`d86a90e8`) and the landing is live (`0d46451d…`); the group backend is preserved WIP on `wip/lf-snapshot-20261217` (slice 2). No 2.2.0 tag, installer workflow run, draft, pointer move or host migration has happened. |
| **2.0.50** | Last published release still served by the public pointer; untouched. |

The 2.2.0 canary boundaries are recorded in
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) and
[design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md):
group host on `vm2`, existing 9VH/84T identities joining, desktop **Create a group** deferred
(`409 group_host_required`), fresh-device enrolment deferred, host-private `/mcp/all` deferred,
2.1.0 held, and `console.saisi.online` kept only transitionally until the canary proves.

The release asset shape is unchanged from 2.1.0: **8 roles / 22-asset** set. The 2.2.0
release tooling and evidence still have to be re-verified under the 2.2.0 behaviour.

## Release tooling state (do not assume complete)

The 2.1.0 release lane (`scripts/finalize-release.py`, `scripts/build-finalize-config.py`,
`scripts/stage-release-bundle.py`, `device/release/**`, `.github/workflows/installer.yml`) still
carries the 2.1.0 asset set (8 roles / 22 assets) and legacy `console.saisi.online` mirror/pointer
references in places. A paused release-tooling pass updated the defaults in
`scripts/verify-release.py`, `scripts/deploy/candidate-check.py`, `scripts/deploy/mirror-pointer.py`
and `scripts/rehearse-release.sh` towards 2.2.0, but its post-edit tests were not run. The 2.2.0
release procedure, asset proof and host/upgrade runbook still need to be written and verified before
any tag is cut. Treat every old command as historical until a 2.2.0 runbook replaces it here.

## What the 2.2.0 canary must prove first

1. Slice 1 finished, gated and committed (local page + local MCP + desktop + light brand + landing +
   docs) with the open defects in the status document closed.
2. Slice 2 group backend green: group/mesh/device tests, group-mcp hook, explicit group address
   (no replayable auto-learn), audit/attribution fixes, adapted old-entry tests, two-process e2e and
   page group UI e2e, independent review.
3. `vm2` migrated to the group host (loopback-only listener; no nginx console vhost change yet),
   `9VH`/`84T` upgraded and joined, acceptance checklist executed with evidence, `2.1.0` still held.
4. Console teardown (`:443` default-deny guard first, then the public origin) only after the canary
   is accepted; `84T`'s `work.saisi.online` bridge stays untouched throughout.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
