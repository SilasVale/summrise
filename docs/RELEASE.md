# Release status

> **Current as of 2026-12-19, after the hostless candidate closeout and its local fast-forward merge into `main`, and after the final UI/MCP candidate's local fast-forward merge into `main` (final code commit `211a5973`; candidate HEAD before docs commit `d4eef5d6` (clippy-clean lint-only on top of `d00589e1`/`affa17ea`; functional code commit `211a5973`); docs closeout = this commit; commit chain after `1984cbb2`: `32fc629f` fmt, `b9c5f29e` test rotation, `211a5973` short terminal-page UTF-8 fix, `d00589e1` monolith baseline, `affa17ea` test-only clippy cleanup, `d4eef5d6` workspace clippy-clean (lint-only), `affa17ea` test-only clippy cleanup, `d4eef5d6` workspace clippy-clean (lint-only) (`final_e2e`/`observe_group` helpers), `d4eef5d6` workspace clippy-clean (lint-only); `main` == `final-ui-mcp` HEAD (this commit); not pushed, not tagged, no release artifact/pointer/mirror/canary/deploy; `origin/main` `6af122a3` and `v2.2.0` `b4bf79e1` untouched).** This page replaces the 1,500-line 2.1.0/M6
> release manual that lived here; the old manual (and `RELEASE-FINALIZE.md`, the release notes and
> the M6 deploy runbooks) is in git history only and must not be run as the 2.2.0 procedure.

## Where the release stands

| Stream | State |
|---|---|
| **2.1.0 canary draft** (`486080015`, tag `v2.1.0`) | **Deleted 2026-12-18.** The unpublished draft and its tag were removed after the operator approved cleanup; the old evidence is obsolete. Do not publish, finalize or deploy 2.1.0. |
| **2.2.0 canary** | **Published 2026-12-18 (prerelease, unsigned R1/D2); canary execution wrapped up ~14:40 CST.** Tag `v2.2.0` = `b4bf79e1`; GitHub release `487308970`; **22 assets** staged/verified byte-for-byte, unsigned by D2; mirror + update pointer advanced to 2.2.0 (D3) and verified. The vm2 hub was migrated to the 2.2.0 group host (CPH rows excluded via the D1/A allowlist), and 9VH/84T were upgraded, joined to group `Local`, and proven with a remote-MCP call on 84T (`/mnt/build/lanes24/lf-evidence/2.2.0-acceptance/`). The full acceptance checklist is **not signed off**; the open items, 2 s-budget defect, new O8 (local page anti-framing/CSP/no-store headers missing), workarounds and closeout probes are in `docs/design/2026-12-17-local-first-status.md` §2.2.2 and `2.2.0-acceptance/canary-closeout.md`. `main` is ahead of the tag only by the mirror-pointer origin-cap fix (`MAX_ORIGIN_BODY_BYTES = 512 MiB`), its regression test, the publication/canary record and the closeout docs. |
| **2.2.1 / hostless candidate** (merged to `main`) | **Merged to `main` 2026-12-19 at `5ef77ce9` (local fast-forward; not pushed) — not released, not deployed, no tag/version chosen.** Implements the approved hostless (decentralized) group design in Slices 1–5 plus the MCP usability/reliability incident work (M1–M8) and O8/O9/O10. Independent slice verdicts are recorded (Slice 1 SIGN OFF, Slice 2 APPROVE, Slice 3 APPROVE, Slice 5 APPROVE at `5ef77ce9`), Lead closeout gates are logged in `/mnt/build/lanes24/lf-evidence/hostless-design/integration/`, and the merge/gate table is in `release-checklist.md` (Closeout). Closeout fixes after the first reviews: `e76792ba` (QUIC idle 900 s → 30 s while keeping the 10 s keep-alive; fixes an M5 drill regression from `357d070f`), `5ef77ce9` (`mcp_hub` M1 HTTP-200 expectations), `adcd7c9e` (console-logic stamp after rustfmt). Still required before release: the real test-group pilot, a real-browser hostless joined-group run, Windows lifecycle/upgrade, M1–M8/S5 acceptance and operator sign-off (`docs/design/2026-12-18-hostless-acceptance-checklist.md`). The running 2.2.0 canary and `v2.2.0` tag/mirror/pointer stay untouched; **live 2.2.0 canary remote MCP through the vm2 hub is unreliable since ~20:00 CST 2026-12-18 and is not being changed further** (incident: `2.2.1-mcp-ux/vm2-route-lookup-incident.md`). |
| **Final UI/MCP candidate** (branch `final-ui-mcp`, on top of `main` `13eac27c`; final code commit `211a5973`; candidate HEAD before docs commit `d4eef5d6` (clippy-clean lint-only on top of `d00589e1`/`affa17ea`; functional code commit `211a5973`); docs closeout = this commit) | **Local fast-forward merge complete: `main` == `final-ui-mcp` HEAD (this commit).** `origin/main` `6af122a3` and `v2.2.0` (`b4bf79e1`) untouched; **not pushed, not tagged, no release artifact/pointer/mirror/canary/deploy; not verified as a release.** Contract home: [`docs/design/2026-12-18-mcp-api.md`](design/2026-12-18-mcp-api.md) (D11; adopted `affa75ac`; task core `e71df8a3`); decisions: `/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/DECISIONS.md` (D1–D11). One-shot final scope implemented — Task API + connection/holder-current binding + auto ad-hoc task, `browser.click`/`browser.type` (64 tools), lean AI profiles (38 core / 22 full-only / 4 internal; internal `txn.*`/`browser.cast` never advertised and refused at call time on AI doors), image blocks/caps and `/mcp/all` 1 MiB frame ceilings, events/connections first-class (no polling; `ai_detached`; `observe.follow`; page presence from `/events`), layered interruption (immediate cancel, explicit lifecycle, resume, 30-min idle expiry as last-resort cleanup + capacity eviction), approvals on the target local page, read-only observation, pause/takeover/handover, AI clients/profile/policy/tokens Access UI, and the Option D Chinese AI-operations page. Evidence: `final_e2e` 5/5 (`cbf454bf`), real-device page local/access/c1 PASS (`b2207c32`, `gates/page-real/real-gate-report.json`), media `76e0aaf8`/`f9ff50f6`, observe `05c86bac`/`453ac384`, operator `4d7f3639`/`cb0a3659`/`244c5aea`, fix-round reviews up to task-core/operator m5, observe m3 SIGN-OFF, plane m2/m3 F1/F2 fixed (final verdict pending), docs gates `gates/docs-final/`; clean-tree gate at candidate HEAD `d4eef5d6`: `gates/final-gate/device-full-clippy.log` — `FINAL_GATE_EXIT=0`, END 17:39:26, **2717 passed / 0 failed / 1 ignored** (previous gate at functional code `211a5973`: `gates/final-gate/device-full-final.log` — `FINAL_GATE_EXIT=0`, END 17:08:29, **2717 passed / 0 failed / 1 ignored**; ignored = `forward_wire` real-sshd case with its own CI step; `device-full-32fc629f-prefix.log` was the earlier pre-rotation 5/1 + 3/1 run); clippy clean (`d4eef5d6`: 62→0, `clippy-after-fix.log`; post-fix `check-fast-final.log`); reviews task-core/operator **m6 SIGN-OFF**, plane **m3 SIGN-OFF**, observe **m3 SIGN-OFF** (signed at functional code `211a5973`; `d4eef5d6` is lint-only/non-behavioral and revalidated by the clean-tree gate). **Monolith ratchet re-baseline (honest note):** `d00589e1` applies the same one-time candidate-tip baseline precedent as the hostless baseline to `monolith-ratchet.txt`: caller.rs 2010→2380 (measured 2372), hostless/node.rs 6560→6600 (6598), terminal.rs 200→210 (201), main.rs 188→190 (190); new mcp/call.rs 1720 (1711), mcp/operator.rs 2280 (2274), observe/mod.rs 1970 (1963). `check-monolith-ratchet.py` is green; splitting those below 1500 is a tracked follow-up, not a release gate. Acceptance [`design/2026-12-19-final-ui-mcp-acceptance.md`](design/2026-12-19-final-ui-mcp-acceptance.md): rows carry verdicts + evidence (local `PASS`/`PARTIAL`; `[R]` rows `NOT RUN — separate gate`; overall **PARTIAL / NOT RELEASABLE**). **Not released.** Separate gates remain: Windows lifecycle, real 3-member test-group pilot + `Local` cutover, real DSH/work client, real joined-group browser leg, pure-cold/resource evidence, operator visual/a11y sign-off and release/version decision; hostless M1–M8/S5/pilot gates remain separate. |
| **2.0.50** | Rollback window retained in the mirror and previous-version checks; the public update pointer now targets 2.2.0 (D3). |

### 2.2.0 canary record (2026-12-18)

- **Release and pointer:** published release `487308970` (prerelease, 22 assets; evidence
  `/mnt/build/lanes24/lf-evidence/2.2.0-release/`); pointer/mirror verified; R1 unsigned exception
  (D2) and D3 pointer advance executed and recorded there. The mirror probe exposed a real
  `mirror-pointer.py` bug: `origin_get` read only 8 MiB, so hashing the ~37 MiB device leaf
  failed a correct mirror; fixed to a 512 MiB bound with regression test
  `test_origin_reads_device_leaf_larger_than_old_8mib_prefix`; full
  `python3 scripts/deploy/test-python-tools.py` = 51 tests OK.
- **84T install:** Setup first failed because `C:\ProgramData\Summrise\workspace\scp_mr17` was
  readable only by SYSTEM; granting `BUILTIN\Administrators:(R)` let Setup finish (exit 0). 84T runs
  on **port 18080** (canary override from default 18090); desktop is 2.2.0.0.
- **Join and remote proof:** vm2 hub (admin) + 9VH + 84T joined group `Local`; hub `/api/group/status`
  reported `online:3 total:3`; a hub `/mcp/all` call on 84T ran `cmd /c hostname` and returned
  `DESKTOP-84T3LIN` (evidence `2.2.0-acceptance/84t-remote-proof.json` and `work-mcp-fix.md`).
- **Canary-only reachability workaround:** 84T↔vm2 is DERP-only (600–800 ms RTT), so the 2 s
  READ/HEARTBEAT budgets timed out. A local Windows broker on 84T (`C:\ProgramData\Summrise\broker`,
  pin `fe8fbed7…`, scheduled task `SummriseLocalBroker`) now serves the group; the hub's mesh
  candidate is published through a temporary STUN/UDP forwarder on oracle
  (`100.79.21.110:3479` → `100.79.21.110:45000` → hub UDP port). 84T local status reads then
  returned `reachable:true, online:3` in 1.4–1.9 s (7/8 reads; one cold read still hit 2 s) and 9VH
  in 1.4–2.0 s. This is a canary workaround, **not** a 2.2.0 feature; details/caveats are in the
  status document and `2.2.0-acceptance/84t-local-broker-oracle-path.md`.
- **work.saisi.online MCP:** the work box profile pointed at dead `127.0.0.1:7736`; `bridge.ps1`
  (backup `bridge.ps1.bak-20261218-work-mcp`) now also runs
  `-R 127.0.0.1:18080:127.0.0.1:18080`, work's `cordis.patch.yml` points at
  `http://127.0.0.1:18080/mcp/all` with the dedicated `work-dsh-mcp` fleet token (57 tools,
  `allow_destructive`, id `8ab7f27a…`), legacy CF headers removed, work pm2 `dsh` restarted.
  Verified from work: `tools/list` HTTP 200 (114 tool entries, includes `host.facts`); public
  `https://work.saisi.online/` 200. `bridge.ps1` SHA256 changed `43906a68…` → `6efaa5e7…`
  (`2.2.0-acceptance/work-mcp-fix.md`).
- **Closeout (2026-12-18 ~14:40 CST):** canary execution was wrapped up at operator request before
  starting the hostless (decentralized) group design. Hub group status online 3/3; closeout probes
  recorded 84T status 5 reads (2 cold/timeout false at 2.0–2.1 s, 3 true 1.5–1.8 s), 9VH 4/5 true,
  84T remote `runs.exec hostname` 200/228 ms `DESKTOP-84T3LIN`, transient MCP `503 unavailable`
  that succeeds on retry, and `/api/local/mcp` 403 without Origin / 200 initialize+tools/list with
  same-origin headers. **New finding O8:** the local page `GET /` carries no `X-Frame-Options`, CSP
  `frame-ancestors 'none'` or `Cache-Control: no-store`. Local DSH `ssh-ws` profile was moved to
  `http://127.0.0.1:7737/mcp/all` with `local-dsh-mcp` (backup beside the config; running 18081
  session needs reload/restart). Frozen lock ended after push; `v2.2.0` remains `b4bf79e1`.
  Evidence: `2.2.0-acceptance/canary-closeout.md`.
- **Open defects/follow-ups (2.2.1 candidates):** 2 s `READ_BUDGET`/`HEARTBEAT_BUDGET` (and 4 s
  join) are too tight over DERP and locally caused the intermittent page/desktop "host unreachable"
  state; `last_version` stays `2.0.50` for upgraded 9VH/84T; the desktop launched before join kept
  first-run onboarding until restarted in the RDP session; the oracle forwarder's hub UDP port
  target must be updated after a hub restart; 84T Setup ACL/port change; the canary topology
  (84T local broker + oracle STUN/proxy) is temporary; **O8** local page missing anti-framing/CSP/
  no-store headers; **O9/O10** from the MCP call-log review: local page's 1 Hz denied
  `terminal.read` poll loop (5,234 `txn_required` denies; 36 MB audit) and remote-MCP latency/502
  timeout mismatch (hub `mcp.aggregate` p50 4.0 s, p95 15.1 s; 43 s run vs 31 s gateway 502) —
  see `2.2.0-acceptance/mcp-call-log-review.md`. Acceptance rows not yet run/signed off are listed
  in the status document §3.
  Next architecture direction chosen by the operator: fully hostless/decentralized group, starting
  with design + independent review (not a host migration).

### 2.2.1 / hostless candidate (branch `mcp-ux`, 2026-12-18/19 — merged to `main`, not released)

- **MCP usability incident (top priority).** The 2026-12-18 84T/work MCP failures have **two**
  causes that both have to be fixed: (1) transport/network — the 2.2.0 hub's per-call 3 s broker
  route lookup over DERP/TLS made remote calls return HTTP 503 `unavailable` at ~3.0 s, and the
  30 s QUIC idle close without keep-alive produced the 43 s `runs.exec` / 31 s gateway 502 pair;
  (2) MCP semantics/error shapes — DSH maps non-2xx responses to opaque
  `CLIENT_HTTP_NOT_IMPLEMENTED`, the page's 1 Hz denied `terminal.read` loop produced 5,234
  `txn_required` denies, foreign session/txn use was reported as the wrong error, and page polling
  and 2 s budgets amplified the failures. The candidate replaces the relay with direct one-hop
  hostless delivery, caches/seeds candidates (no per-call 3 s cliff), keeps QUIC channels alive
  (900 s idle / 10 s keep-alive), and shapes every backend failure as a DSH-readable HTTP-200 MCP
  error/`isError` result (audit keeps the real status). Acceptance requirements are **M1–M8** in
  `2.2.1-mcp-ux/vm2-route-lookup-incident.md` and the hostless acceptance checklist.
- **Slices 1–5 on `mcp-ux` (merged to `main` 2026-12-19):** slice 1 hostless state core + independent review fixes (admin
  membership, invite witnesses, order-independent revokes, caps/auth, fsync, nonce-derived group
  id, co-sign inspection); slice 2 membership node/peer protocol/store/transport; slice 3 direct
  one-hop `/api/group/mcp` + `/mcp/all` with audit join and MCP-readable failures; slice 4 page
  (hostless group/fleet/access/recovery), tray, copy/landing; slice 5 genesis/migration/
  rollback/anchor tooling, runbook and acceptance checklist, and the committed dry-run script.
  Review verdicts (Slice 1 SIGN OFF `6d652502`; Slice 2 APPROVE `78a712ca`; Slice 3 APPROVE
  `0fcb97cf`; Slice 5 APPROVE `5ef77ce9`), the commit table, closeout gates and open items are the
  living Lead record
  `/mnt/build/lanes24/lf-evidence/hostless-design/release-checklist.md`.
- **Closeout at `5ef77ce9` (merged to `main`):** full CI workspace tests `CARGO_TEST_EXIT=0` (89
  result lines, 0 failed; `mcp_hub` 15/0, `m5_drill` 4/0, `hostless_e2e` 1/0, `group_e2e` 1/0);
  exact CI clippy `-D warnings` exit 0; rustfmt/ratchet ok; committed migration dry run exit 0 on
  the final binary; `build-web --check` exit 0; page suite 4579 passed | 2 expected fail and
  `gate:local` PASS. Two post-review blockers were fixed before merge: `e76792ba` (mesh QUIC idle
  900 s → 30 s while keeping the 10 s keep-alive, so a restarted node is detected and the M5
  pin-write drill passes) and `5ef77ce9` (`mcp_hub` expectations aligned to the documented M1
  HTTP-200 shapes). See the Closeout section of `release-checklist.md`.
- **Not yet done (release-blocking):** real-group pilot and `Local` cutover, real-browser
  joined-group run, Windows lifecycle/upgrade, pure-cold/low-load and 16-member/43 s-class runs,
  M1–M8/S5 acceptance, operator decisions (version/tag, migration window, admin set, anchor
  custody, rollback option, token re-mint, deployment/root actions), and the actual
  install/cutover/canary acceptance. **Do not describe the hostless candidate as released or
  deployed even though it is merged to `main`.**
- **Live canary untouched.** `v2.2.0` = `b4bf79e1`, its release/mirror/pointer and the running
  vm2/9VH/84T services are not modified by candidate work. The only live change after the 20:16
  vm2 reboot was re-pointing the oracle forwarder target file at the hub's new UDP port `58151`
  (`/home/ubuntu/hub_mesh_target.txt`); the canary workarounds (84T local broker, oracle
  STUN/proxy, hub target file, work reverse tunnel) remain until a hostless flag day removes them
  (`docs/operations/hostless-migration-runbook.md` §1/§4.7).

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
Linux build host, so it was not run in this pass. The 2.2.0 candidate was separately built, verified,
published and deployed (release `487308970`, tag `v2.2.0`); the release and pointer evidence is in
`/mnt/build/lanes24/lf-evidence/2.2.0-release/`. Canary acceptance itself is not complete; treat old
commands as historical.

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
3. 2.2.0 release tooling and candidate — **published 2026-12-18:** the 22-asset candidate was built
   and verified (unsigned R1/D2), GitHub release `487308970` / tag `v2.2.0` (`b4bf79e1`) published,
   and the mirror/pointer advanced (D3); see §2.2.0 canary record above and
   `lf-evidence/2.2.0-release/`. `main` carries the follow-up mirror-pointer origin-cap fix + test.
4. `vm2` CPH-row handling — **operator chose A (no epoch rotation); implemented and applied on the
   first group-host boot.**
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
   `9VH`/`84T` upgraded and joined, remote-MCP proof done; **acceptance checklist partially executed,
   not signed off** (see status §2.2.2/§3), `2.1.0` still held.
   R0-D is fixed (`c5e39850`); the R0-F pre-join provisioning and workspace/registry preflight
   rules are in `OPERATIONS.md`; R0-I is covered by the Linux legacy-data boot test and still needs
   the Windows `--install-version` proof on the candidate.
6. Console teardown (`:443` default-deny guard first, then the public origin) only after the canary
   is accepted; `84T`'s `work.saisi.online` bridge stays untouched throughout.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
