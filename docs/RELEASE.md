# Release status

> **Current as of 2026-12-18, after slice 2 and the R0-D/F/I canary-readiness work.** This page replaces the 1,500-line 2.1.0/M6
> release manual that lived here; the old manual (and `RELEASE-FINALIZE.md`, the release notes and
> the M6 deploy runbooks) is in git history only and must not be run as the 2.2.0 procedure.

## Where the release stands

| Stream | State |
|---|---|
| **2.1.0 canary draft** (`486080015`, tag `v2.1.0`) | **HELD and obsolete.** Never published. Do not publish, finalize or deploy it; its evidence is marked obsolete. |
| **2.2.0 canary** | **Target; not released.** Slice 1 (local-first page, local MCP, desktop shell, light brand and landing) is committed on `main` as `d86a90e8` and pushed; the landing is live (`0d46451d…`). Slice 2 (group backend on the real mesh, mesh client-dial fix, page group contract, desktop tray group state, real-process group e2e and test retirement) is landed on `main` in the slice-2 commits (`git log --oneline 7e5bb167..main`). R0-D (retired public console origin ignored/not reported) is fixed in `c5e39850`; the R0-F mesh-facts/workspace-pin runbook is in `OPERATIONS.md`; R0-I is covered by the legacy-data boot test (`docs/design/2026-12-17-local-first-status.md` §2.2.1). No 2.2.0 tag, installer workflow run, draft, pointer move or host migration has happened; no candidate installer has been built or installed. |
| **2.0.50** | Last published release still served by the public pointer; untouched. |

The 2.2.0 canary boundaries are recorded in
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) and
[design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md):
group host on `vm2`, existing 9VH/84T identities joining, desktop **Create a group** deferred
(`409 group_host_required`), fresh-device enrolment deferred, host-private `/mcp/all` deferred,
the local `/mcp/all` gateway landed, legacy hub-entry runtime/page and its 19 static-gate
exemptions still present until retired, 2.1.0 held, and `console.saisi.online` kept only
transitionally until the canary proves.

The release asset shape is unchanged from 2.1.0: **8 roles / 22-asset** set. The 2.2.0
release tooling and evidence still have to be re-verified under the 2.2.0 behaviour.

## Release tooling state (do not assume complete)

The 2.1.0 release lane (`scripts/finalize-release.py`, `scripts/build-finalize-config.py`,
`scripts/stage-release-bundle.py`, `device/release/**`, `.github/workflows/installer.yml`) still
carries the 2.1.0 asset set (8 roles / 22 assets) and legacy `console.saisi.online` mirror/pointer
references in places. A partial release-tooling pass updated the defaults in
`scripts/verify-release.py`, `scripts/deploy/candidate-check.py`, `scripts/deploy/mirror-pointer.py`
and `scripts/rehearse-release.sh` towards 2.2.0.

Verified on 2026-12-18: `test-release-role-contract.py`, `test-verify-release.py`,
`test-release-freeze.sh`, `test-release-hub-mode.sh` and `test-stage-release-bundle.py` (with
`SUMMRISE_RELEASE_TEST_SIGNER` pointing at the built `summrise-release`) pass. Still failing from
the 2026-12-17 cleanup: `test-finalize-release.py` (1 error: `finalize-release.py` pins a removed
`.superpowers/.../mirror_adapter.py`) and `test-build-finalize-config.py` (10/12 failures:
`finalize-release.py` and `build-finalize-config.py` pin removed `.superpowers/...` helper copies).
Those two Root finalizer scripts are still 2.1.0/console-origin bound and must be rewritten or
deleted before a **published** 2.2.0 release; a side-loaded canary does not run them (no draft
publication, no pointer move). The 2.2.0 release procedure, asset proof and host/upgrade runbook
still need to be written and verified before any tag is cut. Treat every old command as historical
until a 2.2.0 runbook replaces it here.

**Signing blocker:** the Actions repository currently has `SUMMRISE_LAUNCHER_SEED` and
`SUMMRISE_RELEASE_SEED` (Ed25519 sidecars) but no `WINDOWS_SIGNING_PFX` /
`WINDOWS_SIGNING_PFX_PASSWORD`; `installer.yml` therefore builds an unsigned installer and payload
and prints "no signing certificate configured". R1 says a build without both Ed25519 and
Authenticode is not a released artifact. The operator must either provide the Authenticode
certificate to Actions or explicitly accept an unsigned **side-loaded** canary exception (recorded
in the release record; no GitHub release publication).

## What the 2.2.0 canary must prove first

1. Slice 1 — **done:** committed `d86a90e8` on `main` and pushed, landing live (`0d46451d…`), with
   the slice-1 follow-ups recorded in the status document (non-blocking).
2. Slice 2 — **landed on `main`** in the slice-2 commits: group/mesh/device tests, group-MCP hook,
   explicit group address (auto-learn removed), audit/attribution, adapted old-entry tests, the
   real two-process `group_e2e` and the page group UI fixture legs. Evidence: device 19 suites /
   2067 passed / 1 ignored, mesh 284 passed, clippy and architecture clean, page 183 files / 4333
   passed with eight `gate:local` fixture legs, desktop 231 tests. Not rerun in slice 2: the page's
   `--only real` leg and a real joined-group browser run.
3. 2.2.0 release tooling and candidate — **partly verified, pending:** role/verify/stage/freeze
   tests pass; the 2.1.0-bound `finalize-release.py` / `build-finalize-config.py` and their two
   failing suites still need rewriting (or deletion for a side-loaded-only canary); build and prove
   the candidate (8 roles / 22 assets) with its upgrade evidence and ledger. Signing: Authenticode
   is not configured in Actions (see above).
4. `vm2` migrated to the group host (loopback-only listener; no nginx console vhost change yet),
   `9VH`/`84T` upgraded and joined, acceptance checklist executed with evidence, `2.1.0` still held.
   R0-D is fixed (`c5e39850`); the R0-F pre-join provisioning and workspace/registry preflight
   rules are in `OPERATIONS.md`; R0-I is covered by the Linux legacy-data boot test and still needs
   the Windows `--install-version` proof on the candidate.
5. Console teardown (`:443` default-deny guard first, then the public origin) only after the canary
   is accepted; `84T`'s `work.saisi.online` bridge stays untouched throughout.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
