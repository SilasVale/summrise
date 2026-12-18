# Release status

> **Current as of 2026-12-18, after slice 2, the R0-D/F/I canary-readiness work and the operator's release decisions.** This page replaces the 1,500-line 2.1.0/M6
> release manual that lived here; the old manual (and `RELEASE-FINALIZE.md`, the release notes and
> the M6 deploy runbooks) is in git history only and must not be run as the 2.2.0 procedure.

## Where the release stands

| Stream | State |
|---|---|
| **2.1.0 canary draft** (`486080015`, tag `v2.1.0`) | **Deleted 2026-12-18.** The unpublished draft and its tag were removed after the operator approved cleanup; the old evidence is obsolete. Do not publish, finalize or deploy 2.1.0. |
| **2.2.0 canary** | **Target; not released.** Slice 1 (local-first page, local MCP, desktop shell, light brand and landing) is committed on `main` as `d86a90e8` and pushed; the landing is live (`0d46451d…`). Slice 2 (group backend on the real mesh, mesh client-dial fix, page group contract, desktop tray group state, real-process group e2e and test retirement) is landed on `main` in the slice-2 commits (`git log --oneline 7e5bb167..main`). R0-D (retired public console origin ignored/not reported) is fixed in `c5e39850`; the R0-F mesh-facts/workspace-pin runbook is in `OPERATIONS.md`; R0-I is covered by the legacy-data boot test (`docs/design/2026-12-17-local-first-status.md` §2.2.1). The 2.1.0 Root finalizer lane was removed (see below). **Operator decisions (2026-12-18):** publish the unsigned GitHub release and accept the R1 unsigned exception (no paid Authenticode certificate; SignPath not pursued); advance the 2.0.50 pointer/mirror to 2.2.0 so existing 2.0.50/2.1.0 devices auto-update to the unsigned 2.2.0; for the two stale CPH rows, choose **A** — keep the epoch-1 control store untouched and exclude them from the first group migration via the new allowlist, rather than a live epoch rotation. No 2.2.0 tag, installer workflow run, draft, pointer move or host migration has happened yet; no candidate installer has been built or installed. The vm2 CPH rows stay in the control store by design (allowlist); the first group-host boot is still held until the candidate is ready. |
| **2.0.50** | Last published release still served by the public pointer; untouched. |

The 2.2.0 canary boundaries are recorded in
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) and
[design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md):
group host on `vm2`, existing 9VH/84T identities joining, desktop **Create a group** deferred
(`409 group_host_required`), fresh-device enrolment deferred, host-private `/mcp/all` deferred,
the local `/mcp/all` gateway landed, legacy hub-entry runtime/page and its 19 static-gate
exemptions still present until retired, 2.1.0 held, and `console.saisi.online` kept only
transitionally until the canary proves.

The release asset shape is unchanged from 2.1.0: **8 roles / 22-asset** set.

## Release tooling state (do not assume complete)

**The old 2.1.0 Root finalizer lane was deleted on 2026-12-18 (operator decision D6).** Removed:
`scripts/finalize-release.py`, `scripts/build-finalize-config.py`, `scripts/test-finalize-release.py`,
`scripts/test-build-finalize-config.py`, the Rust `device/release/src/finalize_validate/**` module,
the `summrise-stage finalize-check` subcommand, its CLI test and fixtures, and the finalize-config
offline proof in `scripts/rehearse-release.sh`. The 2.2.0 release flow uses the staged 22-asset
bundle with `scripts/deploy/candidate-check.py`, `scripts/verify-release.py`,
`scripts/deploy/mirror-pointer.py`, the GitHub API (release draft/publish) and the controlled
mirror/pointer steps — not the retired finalizer. `scripts/stage-release-bundle.py` and
`device/release/src/release_bundle/**` remain as the staging/verification layer.

Verified on 2026-12-18 after the deletion: `python3 scripts/test-release-role-contract.py`
(`ROLE_CONTRACT_OK 8 roles / 22 assets`), `python3 scripts/test-verify-release.py`,
`bash scripts/test-release-freeze.sh`, `bash scripts/test-release-hub-mode.sh`,
`python3 scripts/test-stage-release-bundle.py` (with `SUMMRISE_RELEASE_TEST_SIGNER` pointing at the
built `summrise-release`), `cargo test --manifest-path device/Cargo.toml -p summrise-release`
(10 test binaries/suites, all ok) and `cargo clippy -p summrise-release --all-targets -- -D warnings`
all pass; `cargo fmt --check` is clean. `scripts/rehearse-release.sh` still needs `makensis` and a
Linux build host, so it was not run in this pass. The 2.2.0 release procedure and host/upgrade runbook
still need to be executed and recorded before the canary is accepted; treat every old command as
historical.

**Signing exception (operator decision D2, 2026-12-18):** the Actions repository has
`SUMMRISE_LAUNCHER_SEED` and `SUMMRISE_RELEASE_SEED` (Ed25519 sidecars) but no
`WINDOWS_SIGNING_PFX` / `WINDOWS_SIGNING_PFX_PASSWORD`; `installer.yml` therefore builds an
unsigned installer and payload. The operator explicitly declined a paid Authenticode certificate,
did not pursue SignPath, and accepted an **unsigned GitHub release exception** under R1. This
exception must be recorded in the release record; Windows may show "Unknown publisher" in
SmartScreen. The operator also approved (D3) advancing the update pointer/mirror to 2.2.0 so
existing 2.0.50/2.1.0 devices auto-update to the unsigned 2.2.0; the risk is accepted and must be
recorded in the release and acceptance records.

## What the 2.2.0 canary must prove first

1. Slice 1 — **done:** committed `d86a90e8` on `main` and pushed, landing live (`0d46451d…`), with
   the slice-1 follow-ups recorded in the status document (non-blocking).
2. Slice 2 — **landed on `main`** in the slice-2 commits: group/mesh/device tests, group-MCP hook,
   explicit group address (auto-learn removed), audit/attribution, adapted old-entry tests, the
   real two-process `group_e2e` and the page group UI fixture legs. Evidence: device 19 suites /
   2067 passed / 1 ignored, mesh 284 passed, clippy and architecture clean, page 183 files / 4333
   passed with eight `gate:local` fixture legs, desktop 231 tests. Not rerun in slice 2: the page's
   `--only real` leg and a real joined-group browser run.
3. 2.2.0 release tooling and candidate — **old finalize lane removed; candidate pending:** the
   role/verify/stage/freeze checks pass and the 2.1.0 finalizer lane is deleted; build and prove the
   candidate (8 roles / 22 assets) with its upgrade evidence and ledger, publish it as the approved
   unsigned GitHub release and advance the pointer/mirror (D2/D3).
4. `vm2` CPH-row handling — **operator chose A (no epoch rotation); implemented, migration pending.**
   OPS-1 found two stale `DESKTOP-CPH4KB2` rows in the five-row 2.1.0 control store. Removing a
   device through the old hub control API (`DELETE /fleet/:id`) advances the workspace
   `grant_epoch` (1 → 2 → 3 for two rows); only the epoch-1 and epoch-2 subkey custody files exist,
   and the old hub's `role.json` points at the epoch-1 subkey, so after the first removal the old
   hub could not mint an epoch-2 assertion and the second removal failed (`stale_epoch`). The
   pre-removal backup was restored (vm2 healthy at `grant_epoch:1` with the five original rows).
   The operator chose **A**: keep the epoch-1 control store untouched and make the first group
   migration seed only the hub, 9VH and 84T via `SUMMRISE_GROUP_MIGRATION_MEMBERS` (the two CPH
   rows remain in the control registry and never become group roles); the implementation and
   tests are in the same 2026-12-18 release-tooling commit. The first group-host boot must set that
   allowlist and record `group.json` (three roles) plus the unchanged `devices.json` (five rows).
5. `vm2` migrated to the group host (loopback-only listener; no nginx console vhost change yet),
   `9VH`/`84T` upgraded and joined, acceptance checklist executed with evidence, `2.1.0` still held.
   R0-D is fixed (`c5e39850`); the R0-F pre-join provisioning and workspace/registry preflight
   rules are in `OPERATIONS.md`; R0-I is covered by the Linux legacy-data boot test and still needs
   the Windows `--install-version` proof on the candidate.
6. Console teardown (`:443` default-deny guard first, then the public origin) only after the canary
   is accepted; `84T`'s `work.saisi.online` bridge stays untouched throughout.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
