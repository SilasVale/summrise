# Release status

> **2026-12-28 v2.2.17 patch release (current).** `v2.2.17` is the published release
> and live canary pointer: source `main` `7b79afe64322b1986e9927a899e11f7b119a61ba` (`7b79afe6`), annotated tag `v2.2.17`,
> GitHub release `500453603` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.17`,
> published `2026-12-28T06:40:48Z`, prerelease, 22 assets, E2a internal-trust signed — **not
> public trust**), source-SHA CI run `52233650900` (attempt 1, all five jobs success) and installer
> run `52237036402` (attempt 1, both jobs success; E2a sign + verify 7/7). Mirror `/installers/releases/v2.2.17/canary/`;
> pointer `548c149121ea7d90072dd998b60012b75ae8d43d8743db35cf5a1d1ac8097b4f` (605 bytes; previous `a4bcd60005148b670412f901983bbb5fcfa3dc4b4e9893a150096d99cf56fd1c`; rollback
> **`2.2.16`**, with 2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained;
> `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**).
> **Patch release on 2.2.16 — protocol/topology/group state/token format unchanged.** Fixes
> the four 2.2.16 defects: device rollback page action (`--install-version ... --restart`),
> `summrise-ops` account-name truncation, R-3 terminal rows carrying `session_id`, and the
> policy-fence token notice (`tokens_revoked`, `revokes_fleet_tokens`, `warning`; revocation
> semantics kept, re-issue tokens after a policy change). Starts Phase 3: native lifecycle
> browser probe and retirement of the legacy 9VH console kit. The 2.2.16 Attribution &
> Trust / one-task page / page access / isolation rules stand; E2a remains internal trust
> only (E2b public trust OWNER/open; SmartScreen may still warn).
> Rollout: hub on 2.2.17 `role: node`, oracle target `100.85.163.159:40589` -> `100.85.163.159:51698`,
> group `Local` 3/3; 9VH: 2.2.16 -> 2.2.17, previous=2.2.16, Setup attempt 1 with live browser engine (F3), E2a root+payload 5/5, data 773/core 672/workspace 350 preserved, ACL/keys ok, desktop 5, native repair task; 84T: 2.2.16 -> 2.2.17, previous=2.2.16, Setup attempt 1 with live browser engine (F3), E2a root+payload 5/5, data 2339/core 2238/workspace 2206 preserved, ACL/keys ok, desktop 5, native repair task (signed Setup pre-staged over the vm2 Tailscale mirror because 84T's origin route was ~120 KB/s; SHA-256 + E2a verified); backup `/var/backups/summrise-pre-2.2.17-20261228T064105Z`.
> Cleanup: 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; page 200 and panel 2.2.17; receiver stopped and probe token revoked. Live verify: LIVE_VERIFY PASS (exit 0): hub contract/A1/A2/A3/diagnostics/C2/cleanup; 9VH/84T page/C2/CP936/A4 denial/local A1/live follow; D2: D2 both PASS; 9VH PASS (56 product-browser calls, 18.01 s, 3 screenshots); 84T PASS (56 product-browser calls, 123.2 s, 3 screenshots).
> Device rollback: 9VH and 84T PASS: official page rollback 2.2.17 -> 2.2.16 then roll-forward with the verified 2.2.17 Setup (9VH 45.6 s, 84T 95.0 s); data/ACL/keys preserved, E2a verified.
> R-3 2.2.17 rerun: PASS (direct target-authoritative audit merge; 14/14 checks; standard /api/group/audit fanout was partial for 84T: audit.read timed out at 1.5 s on its slow link, target rows read from 84T local audit) (task `task-fe209fc2c119e368-80bd86-6`; evidence `/home/zss/lf-evidence/2.2.17-release/R-3-20261228`); the signed
> 2026-12-20 R-3 row remains NOT RUN and the 2026-12-28 acceptance addendum records the
> rerun without changing that verdict.
> Gates: 97 test binaries, 4331 passed / 0 failed / 1 ignored (summrise-device 2438; summrise-ops 95); page typecheck; 213 files / 4929 passed, 2 expected fail; build; build-web.sh --check;
> gate:local 8/8 legs passed (local, home, states, layout, access, update, devices, en); xwin launch tests. Docs closeout `the docs closeout commit on main after the release (commit id recorded in EVIDENCE.md §13)`
> (CI `recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md §13)`). Evidence: `/home/zss/lf-evidence/2.2.17-release/`.

> **Prior release records (2026-12-27 and earlier; historical, not current):** the 2.2.16
> single-release record (attribution/trust + one-task page + device rollback known defect) is
> in [docs/history/2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md); the
> 2.2.15 hardening record is in
> [docs/history/2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md); the
> 2.2.14 read-only desktop workbench record and earlier prior-state/release-history blocks are
> in [docs/history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md),
> [docs/history/2026-12-26-release-history.md](history/2026-12-26-release-history.md) and
> [docs/history/2026-12-26-prior-state.md](history/2026-12-26-prior-state.md).

## Where the release stands

| Stream | State |
|---|---|
| **2.2.17 patch release (current)** | Published 2026-12-28; source `main` `7b79afe6`, tag `v2.2.17`, release `500453603`, 22 assets, E2a internal-trust signed; hub/9VH/84T on 2.2.17; group `Local` 3/3. Details in the block above. |
| **2.2.16 single release (rollback)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md). |
| **2.2.15 hardening canary (retained)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md). |
| **2.2.14 (retained)** | Retained pointer/mirror and assets (2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained). Record: [2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md). |
| **2.2.13 / 2.2.2 / 2.1.0 / 2.2.0 / 2.2.1** | Withdrawn and deleted, or historical; see the [history archive](history/2026-12-26-release-history.md) and git history. |

**Acceptance (signed 2026-12-20; unchanged):** **accepted canary, PARTIAL / WAIVED** — not a full
`R-1`..`R-6` PASS (`R-3` NOT RUN on 2026-12-20; waivers in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). The
[2026-12-28 acceptance addendum](design/2026-12-28-acceptance-addendum.md) records the
2.2.17 patch facts, the R-3 2.2.17 rerun (PASS (direct target-authoritative audit merge; 14/14 checks; standard /api/group/audit fanout was partial for 84T: audit.read timed out at 1.5 s on its slow link, target rows read from 84T local audit)), the device rollback drill and the
E2a internal-trust wording; the
[2026-12-27 addendum](design/2026-12-27-v2.2.16-acceptance-addendum.md) records the 2.2.16
closeout. Neither is a new operator sign-off, and neither changes the signed verdict. `R-1`
visual/serial, `R-5` scale, `S5.2` pilot, B4 external pilot, E2b public trust, E1 landing and
E3 macOS remain waived/pending/OWNER; the 2.2.15 hardening addendum
(`docs/design/2026-12-27-acceptance-addendum.md`) remains the 2.2.15 record.

## Release tooling and signing (current)

The release shape is the **8-role / 22-asset** staged bundle: `scripts/stage-release-bundle.py`
stages and verifies it; `scripts/deploy/candidate-check.py`, `scripts/verify-release.py`,
`scripts/deploy/mirror-pointer.py`, the GitHub API (release draft/publish) and the controlled
mirror/pointer steps run the candidate/mirror/pointer/verify flow. Reusable helpers live in
[`tools/release/`](../tools/release/README.md): `tools/release/current-state` validates and
renders the current-state facts from a closeout-values file, and `tools/release/prune-evidence`
prints (and with `--apply` prunes) large intermediate release artifacts while keeping JSON, logs,
screenshots, reports and scripts; the 2.2.17 evidence package stays under the evidence root. The
retired 2.1.0 Root finalizer lane and its history are recorded in the
[history archive](history/2026-12-26-release-history.md).

**Signing status (2.2.17):** E2a internal-trust Authenticode signing is in place for the
Windows payload and `SummriseSetup-2.2.17-canary.exe`; installer CI signs and verifies the
chain to the committed internal root, and 9VH/84T import the root during the rollout.
This is **internal trust only**, not public trust: E2b (SignPath Foundation primary,
SSL.com OV + eSigner fallback per `e2b-signing-options.md`; Azure Trusted Signing is not
viable without an eligible-country entity) is an OWNER decision and is not claimed; machines
without the internal root and SmartScreen on ordinary machines may still show an unknown
publisher. Earlier releases through 2.2.15 were unsigned (R1/D2 accepted exception); that
historical fact is kept in the archive.

## Adding a new release (next closeout)

1. At the top of this file, add the new dated current block (source/tag/release/CI/installer,
   pointer, rollback, verification, rollout, cleanup, known limits, acceptance, evidence) above
   the existing block.
2. Move the superseded current block into a new dated file in `docs/history/` linked from
   [docs/history/README.md](history/README.md) (2.2.16 did this in
   [docs/history/2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md)), and update
   the "Where the release stands" rows and rollback assets in the new current block.
3. Update the matching current blocks in `README.md`, `AGENTS.md`, `docs/PRODUCT.md`,
   `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`; keep
   older facts in the archive, not in the current blocks.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
