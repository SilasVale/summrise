# Release status

> **2026-12-27 v2.2.16 single release (current).** `v2.2.16` is the published release and live
> canary pointer: source `main` `ea62f4e7395986f9e2d8ea249b4a38b80ff4c8d7` (`ea62f4e7`), annotated tag
> `v2.2.16`, GitHub release `499538954` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.16`,
> published `2026-12-27T12:45:03Z`, prerelease, 22 assets, E2a internal-trust signed — **not public
> trust**), source-SHA CI run `52103830780` (attempt 1, all five jobs success) and installer run
> `52106622237` (attempt 1, both jobs success; E2a sign + verify 7/7). Mirror `/installers/releases/v2.2.16/canary/`;
> pointer `a4bcd60005148b670412f901983bbb5fcfa3dc4b4e9893a150096d99cf56fd1c` (605 bytes; previous `48730d3a814941aa5f06be563e7850f910a2f78bf08fb172e3bf83e8c561eafe`; rollback
> **`2.2.15`**, with 2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained; `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**).
> **Attribution & Trust + one-task page + page access + device rollback + retirement/isolation.**
> R-3/hard contract: client headers (`X-Summrise-Client-Id/Name/Version`) and `task.begin` are
> required before non-ambient AI work; audit rows carry client identity, `task_id`, `run_id`,
> `session_id`, `txn_id`; client-scoped task binding; auto-task hygiene; hard contract: **enforced (headers + task required; live A7 checks and the R-3 DSH run)**.
> E2a: internal-trust signed (E2a): 7 payload files signed and verified in CI; root 6b67429e... installed on 9VH/84T; internal trust only, E2b public trust OWNER/open (internal trust only; E2b public trust is OWNER/open; SmartScreen may still
> warn without the root). Page: one-task home + settings (AI 接入/更新与回滚/设备与群组/高级) + 展开实时画面 read-only overlay (2.2.14 workbench, no human controls). Access: scoped, short-lived, revocable invite (code/QR; text primary) + AI client list + manual MCP fallback. Device rollback: FAIL (page action, known defect in 2.2.16): POST /api/local/update/rollback -> 502 rollback_failed "signature does not verify" (--apply release-key-only vs Setup/launcher-key 2.2.15 sidecar); launcher --install-version --restart diagnostic PASS on 9VH (84T NOT RUN);
> hub rollback: PASS (2.2.16->2.2.15 1099 ms; 2.2.15->2.2.16 1079 ms; group 3/3; oracle 50305->50765->40589; 44.8 s). Legacy retirement: legacy public-console/hub-entry paths retired or deprecated with owners/dates; no login, operator token/cookie or public console origin; active surface = local page + MCP doors. Isolation: browser-profile isolation + operator-only plugin installation (unsandboxed code warning); no third-party marketplace; member_page_destructive=false on Local, fleet tokens keep per-token consent.
> Rollout: hub on 2.2.16 `role: node`, oracle target `100.85.163.159:54051` -> `100.85.163.159:50305`,
> group `Local` 3/3; 9VH: 2.2.15 -> 2.2.16, previous=2.2.15, Setup attempt 1 with live browser engine (F3), E2a root+payload 5/5, data 779/core 678/workspace 356 preserved, ACL/keys ok, desktop 5, native repair task; 84T: 2.2.15 -> 2.2.16, previous=2.2.15, Setup attempt 1 with live browser engine (F3), E2a root+payload 5/5, data 2333/core 2237/workspace 2205 preserved, ACL/keys ok, desktop 5, native repair task; previous=2.2.15. Backup:
> `/var/backups/summrise-pre-2.2.16-20261227T124539Z`. Cleanup: 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; page 200 and panel 2.2.16; receiver stopped and probe token revoked. Live verify: LIVE_VERIFY PASS (exit 0): hub contract/A1/A2/A3/diagnostics/C2/cleanup; 9VH/84T page/C2/CP936/A4 denial/local A1/live follow; D2 both PASS. D2: 9VH PASS (56 product-browser calls, 20.26 s, 3 screenshots); 84T PASS (56 product-browser calls, 27.49 s, 3 screenshots).
> R-3 2.2.16 rerun: **PARTIAL** (task-fe209fc2c119e368-8adb35-19); the signed 2026-12-20 R-3 row remains NOT RUN
> and the 2026-12-27 acceptance addendum records the re-scoped status without changing that verdict.
> **Known defects in the shipped 2.2.16 (not fixed in `ea62f4e7`):** device rollback page action fails (502 rollback_failed; --apply release-key-only vs Setup/launcher-key sidecar; launcher --install-version --restart path works on 9VH, 84T not rolled back); summrise-ops session user/proc list --owner drop the last character; policy fence revokes all existing fleet tokens (re-mint after policy); R-3 terminal write/read/close audit rows omit session_id.
> Gates: device tests 19 crates: 4325 passed / 0 failed / 1 ignored (summrise-device 2521; summrise-ops 99); page typecheck; 213 files / 4929 passed, 2 expected fail; build; build-web.sh --check; desktop 251 passed / 0 failed; gate:local
> 8/8 legs passed (local, home, states, layout, access, update, devices, en). Docs closeout `the docs closeout commit on main after the release (commit id recorded in EVIDENCE.md §13)` (CI `recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md §13)`). Evidence: `/home/zss/lf-evidence/2.2.16-release/`.

> **Prior release records (2026-12-27 and earlier; historical, not current):** the 2.2.15
> hardening record is in
> [docs/history/2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md); the
> 2.2.14 read-only desktop workbench record and earlier prior-state/release-history blocks are
> in [docs/history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md),
> [docs/history/2026-12-26-release-history.md](history/2026-12-26-release-history.md) and
> [docs/history/2026-12-26-prior-state.md](history/2026-12-26-prior-state.md).

> **Prior release records (2026-12-26 and earlier; historical, not current):** the 2.2.14 release
> record is in
> [docs/history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md); the
> 2.2.13–2.2.0 per-release prior-state blocks, the old "Where the release stands" table, the
> 2.2.7–2.2.0 canary records, the 2.2.1 hostless candidate record, the old release-tooling state and
> the 2.2.0 canary checklist are preserved in
> [docs/history/2026-12-26-release-history.md](history/2026-12-26-release-history.md).

## Where the release stands

| Stream | State |
|---|---|
| **2.2.16 single release (current)** | Published 2026-12-27; source `main` `ea62f4e7`, tag `v2.2.16`, release `499538954`, 22 assets, E2a internal-trust signed; hub/9VH/84T on 2.2.16; group `Local` 3/3. Details in the block above. |
| **2.2.15 hardening canary (rollback)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md). |
| **2.2.14 (retained)** | Retained pointer/mirror and assets (2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained). Record: [2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md). |
| **2.2.13 / 2.2.2 / 2.1.0 / 2.2.0 / 2.2.1** | Withdrawn and deleted, or historical; see the [history archive](history/2026-12-26-release-history.md) and git history. |

**Acceptance (signed 2026-12-20; unchanged):** **accepted canary, PARTIAL / WAIVED** — not a full
`R-1`..`R-6` PASS (`R-3` NOT RUN on 2026-12-20; waivers in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). The
[2026-12-27 acceptance addendum](design/2026-12-27-v2.2.16-acceptance-addendum.md) records the
2.2.16 closeout facts, the re-scoped `R-3` entry (`R3_STATUS`: PARTIAL), the E2a
internal-trust wording and the hub/device rollback results; it is not a new operator
sign-off and does not change the signed verdict. `R-1` visual/serial, `R-5` scale,
`S5.2` pilot, B4 external pilot, E2b public trust, E1 landing and E3 macOS remain
waived/pending/OWNER; the 2.2.15 hardening addendum (`docs/design/2026-12-27-acceptance-addendum.md`) remains the 2.2.15
record.

## Release tooling and signing (current)

The release shape is the **8-role / 22-asset** staged bundle: `scripts/stage-release-bundle.py`
stages and verifies it; `scripts/deploy/candidate-check.py`, `scripts/verify-release.py`,
`scripts/deploy/mirror-pointer.py`, the GitHub API (release draft/publish) and the controlled
mirror/pointer steps run the candidate/mirror/pointer/verify flow. Reusable helpers live in
[`tools/release/`](../tools/release/README.md): `tools/release/current-state` validates and
renders the current-state facts from a closeout-values file, and `tools/release/prune-evidence`
prints (and with `--apply` prunes) large intermediate release artifacts while keeping JSON, logs,
screenshots, reports and scripts; the 2.2.15 evidence package stays under the evidence root. The
retired 2.1.0 Root finalizer lane and its history are recorded in the
[history archive](history/2026-12-26-release-history.md).

**Signing status (2.2.16):** E2a internal-trust Authenticode signing is in place for the
Windows payload and `SummriseSetup-2.2.16-canary.exe`; installer CI signs and verifies the
chain to the committed internal root, and 9VH/84T import the root during the rollout.
This is **internal trust only**, not public trust: E2b (SignPath Foundation or Azure
Trusted Signing) is an OWNER decision and is not claimed; machines without the internal
root and SmartScreen on ordinary machines may still show an unknown publisher. Earlier
releases through 2.2.15 were unsigned (R1/D2 accepted exception); that historical fact is
kept in the archive.

## Adding a new release (next closeout)

1. At the top of this file, add the new dated current block (source/tag/release/CI/installer,
   pointer, rollback, verification, rollout, cleanup, known limits, acceptance, evidence) above
   the existing block.
2. Move the superseded current block into a new dated file in `docs/history/` linked from
   [docs/history/README.md](history/README.md) (2.2.15 did this in
   [docs/history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md)), and update
   the "Where the release stands" rows and rollback assets in the new current block.
3. Update the matching current blocks in `README.md`, `AGENTS.md`, `docs/PRODUCT.md`,
   `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`; keep
   older facts in the archive, not in the current blocks.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
