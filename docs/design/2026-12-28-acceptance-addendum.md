# Acceptance addendum — v2.2.17 patch release (2026-12-28)

**Status:** dated addendum to the 2026-12-20 operator-signed `R-1`..`R-6` acceptance record
(`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). It does **not** rewrite that
record, convert any row, or start a new acceptance round. The signed verdict remains **accepted
canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20). This addendum records what the v2.2.17
patch release fixed, what it re-ran, and what remains open. Release truth is
[docs/RELEASE.md](../RELEASE.md); if this addendum and RELEASE.md disagree, RELEASE.md wins.

## 1. What v2.2.17 adds

`v2.2.17` (`7b79afe64322b1986e9927a899e11f7b119a61ba`) is a **patch release on 2.2.16**: protocol, topology, group state,
data layout and token format are unchanged, and the 2.2.16 acceptance scope (Attribution & Trust,
one-task page, page access, device rollback, retirement/isolation) still stands. It fixes the four
defects recorded against 2.2.16 and starts the optional Phase 3 cleanup:

1. **Device rollback page action** (`f436ede1`): `POST /api/local/update/rollback` now hands the
   previous version to the launcher as `--install-version ... --restart`; the previous 2.2.16
   failure (`502 rollback_failed`, signature does not verify) was `--apply` verifying the
   Setup-installed sidecar with the release key only.
2. **`summrise-ops` account-name truncation** (`1457bdb7`): `session user` / `proc list --owner`
   keep the last character of the account name.
3. **R-3 terminal attribution** (`d5f02e70`): terminal rows (`write`/`read`/`close`/...) carry the
   terminal `session_id` via `session_arg`.
4. **Policy-fence token notice** (`1a6c7551`): policy/epoch responses carry `tokens_revoked`,
   `revokes_fleet_tokens` and `warning`; the destructive page-policy change keeps its revocation
   semantics (re-issue tokens after a policy change), now with a clear warning and re-onboard
   guidance in the page and docs.
5. **Phase 3 start** (`7b79afe6`): the lifecycle browser probe uses native
   `summrise_ops::proc::processes()`; the legacy 9VH console kit and its guards are retired; the
   `docs/MAINTENANCE.md` record and design notes are updated. Installer CI PowerShell steps are
   CI infrastructure and were not changed.

## 2. Release facts

| Item | Value |
|---|---|
| Release | tag `v2.2.17` = `7b79afe64322b1986e9927a899e11f7b119a61ba`; GitHub release `500453603` published `2026-12-28T06:40:48Z` (prerelease, 22 assets, E2a internal-trust signed) |
| Source CI | `52233650900` — attempt 1, all five jobs success |
| Installer CI | `52237036402` — attempt 1, both jobs success; E2a sign + verify 7/7 |
| Mirror / pointer | `/installers/releases/v2.2.17/canary/`; pointer `548c149121ea7d90072dd998b60012b75ae8d43d8743db35cf5a1d1ac8097b4f` (605 bytes; previous `a4bcd60005148b670412f901983bbb5fcfa3dc4b4e9893a150096d99cf56fd1c`) |
| Rollback | `2.2.16` (retained: 2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4) |
| Verify | `verify-release`: 67 PASS / 0 FAIL, VERDICT=PASS |
| Hub | 2.2.17 `role: node`, group `Local` 3/3, oracle target `100.85.163.159:40589` -> `100.85.163.159:51698`; backup `/var/backups/summrise-pre-2.2.17-20261228T064105Z` |
| Rollout | 9VH: 2.2.16 -> 2.2.17, previous=2.2.16, Setup attempt 1 with live browser engine (F3), E2a root+payload 5/5, data 773/core 672/workspace 350 preserved, ACL/keys ok, desktop 5, native repair task; 84T: 2.2.16 -> 2.2.17, previous=2.2.16, Setup attempt 1 with live browser engine (F3), E2a root+payload 5/5, data 2339/core 2238/workspace 2206 preserved, ACL/keys ok, desktop 5, native repair task (signed Setup pre-staged over the vm2 Tailscale mirror because 84T's origin route was ~120 KB/s; SHA-256 + E2a verified) |
| Live verification | LIVE_VERIFY PASS (exit 0): hub contract/A1/A2/A3/diagnostics/C2/cleanup; 9VH/84T page/C2/CP936/A4 denial/local A1/live follow; D2: D2 both PASS; 9VH PASS (56 product-browser calls, 18.01 s, 3 screenshots); 84T PASS (56 product-browser calls, 123.2 s, 3 screenshots) |
| Device rollback drill | 9VH and 84T PASS: official page rollback 2.2.17 -> 2.2.16 then roll-forward with the verified 2.2.17 Setup (9VH 45.6 s, 84T 95.0 s); data/ACL/keys preserved, E2a verified |
| Cleanup | 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; page 200 and panel 2.2.17; receiver stopped and probe token revoked |
| E2a | Internal-trust signing only (root installed on 9VH/84T); E2b public trust remains an OWNER decision and is not claimed |

Evidence root: `/home/zss/lf-evidence/2.2.17-release/`.

## 3. Gates (recorded in the evidence root)

| Gate | Result |
|---|---|
| `scripts/check.sh` (cargo tests, clippy `-D warnings`, fmt, xtask contracts, monolith ratchet, release bundle, device smoke) | 97 test binaries, 4331 passed / 0 failed / 1 ignored (summrise-device 2438; summrise-ops 95) |
| Page (`typecheck`, jsdom suite, `build`, `build-web.sh --check`) | 213 files / 4929 passed, 2 expected fail; build; `build-web.sh --check` pass |
| `npm run gate:local` (real browser, local origin) | 8/8 legs passed (local, home, states, layout, access, update, devices, en) |
| Cross-compile | `cargo xwin check -p summrise-launch --tests --target x86_64-pc-windows-msvc` exit 0 |
| Deploy tooling | `scripts/deploy/test-python-tools.py` 42 OK; `scripts/deploy/test-shell-tools.sh` `SHELL_TOOLS_OK` |

## 4. R-3 attribution — 2.2.17 rerun

**Result:** PASS (direct target-authoritative audit merge; 14/14 checks; standard /api/group/audit fanout was partial for 84T: audit.read timed out at 1.5 s on its slow link, target rows read from 84T local audit) — task `task-fe209fc2c119e368-80bd86-6` on 84T through the fleet door, client `dsh-local` /
`DeepSeek Harness` `0.4.0-alpha.1`, one task; evidence `/home/zss/lf-evidence/2.2.17-release/R-3-20261228`.

The rerun repeats the re-scoped 2.2.16 R-3 checks with a real DSH headless client: client headers,
task begin/status/end, a real PTY terminal create/write/read/close, files write/read, short and
long `runs.exec`, and the audit window. The 2.2.17 fix is that the terminal rows now carry the
terminal `session_id`; the audit asserts that and the same attribution/no-cross-client/no-refusal
rules. On the slow 84T link the hub's Activity fanout timed out for 84T at its 1.5 s peer budget,
so the target rows were read directly from 84T's local audit and merged target-authoritatively
with the hub caller rows (the same join/merge rule as the hub); all 14 audit checks pass (16
target rows carry `task_id`; four terminal rows carry `session_id = session-1`). The original
fanout result and the direct merge are both kept in `/home/zss/lf-evidence/2.2.17-release/R-3-20261228/` (`audit.json`,
`audit-direct-merged.json`, `AUDIT-NOTE.md`). A PASS here records the rerun result only — it does
**not** convert the signed 2026-12-20 `R-3` row, which remains **NOT RUN**.

## 5. Rollback drills

- **Device rollback (9VH and 84T):** 9VH and 84T PASS: official page rollback 2.2.17 -> 2.2.16 then roll-forward with the verified 2.2.17 Setup (9VH 45.6 s, 84T 95.0 s); data/ACL/keys preserved, E2a verified. The drill rolls 2.2.17 back to 2.2.16
  through the official local-page action and then rolls forward by re-running the verified 2.2.17
  Setup; data, ACL and key files are checked before/after.
- **Hub rollback:** the 2.2.17 hub switch keeps the 2.2.16 hub binary and the pre-2.2.17 backup
  `/var/backups/summrise-pre-2.2.17-20261228T064105Z`; the hub is not downgraded during this patch drill.

## 6. What remains PARTIAL / WAIVED / OWNER / not claimed

- The 2026-12-20 acceptance stays **accepted canary, PARTIAL / WAIVED**; `R-1` visual/serial,
  `R-5` scale, `S5.2` pilot, `B4` external pilot remain waived/pending; `R-3` 2026-12-20 NOT RUN.
- **OWNER items not claimed done:** E2b public trust (SignPath Foundation primary, SSL.com OV +
  eSigner fallback per `e2b-signing-options.md` in the evidence root; no purchase or pipeline
  change), B4 external pilot, E1 landing deploy, E3 macOS, E4 cadence.
- E2a is **internal trust only**; SmartScreen may still warn on machines without the internal root.
- Phase 3 is started, not complete: the native lifecycle probe and legacy 9VH console-kit
  retirement are done; the remaining no-PowerShell residuals in
  `docs/design/2026-12-28-no-powershell-runtime.md` §9 and the installer CI PowerShell steps stay
  open.
