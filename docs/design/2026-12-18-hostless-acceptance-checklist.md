# Hostless candidate acceptance checklist (2026-12-18)

> **Status note (updated 2026-12-29, v2.2.20):** this is the design-time hostless candidate
> acceptance checklist (2026-12-18), kept as the gate map (M1–M8, S5.1–S5.9, O8/O9/O10); no row
> here is a current gate. The hostless cutover (R-2/S5) was executed on 2026-12-20 (vm2 hub
> `role: node`, group `Local` 3/3); `v2.2.20` is the current release
> ([RELEASE.md](../RELEASE.md)). The 2026-12-20 acceptance execution and operator sign-off remain
> **accepted canary, PARTIAL / WAIVED, not a full PASS** (signed 19:20 CST; `R-3` NOT RUN; S5.2
> pilot and R-5 scale waived; R-1 visual/serial waived; F3 open follow-up; topology residual +
> lossy option-b rollback accepted) — see
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`. **S5.8 was not met** (oracle
> STUN + vm2 broker/relay remain; 84T broker retired). The 2.2.15–2.2.20 acceptance addenda record
> the later reruns, rollbacks and cleanup; the signed 2026-12-20 verdict is unchanged. The rows
> below remain the design-time checklist.

Status (at writing, 2026-12-18): **design-time checklist; the hostless cutover was executed on
2026-12-20 and the 2026-12-20 acceptance is signed accepted canary, PARTIAL / WAIVED (`R-3` NOT
RUN on 2026-12-20).** This checklist supersedes the host-shaped acceptance rows for the hostless
candidate and complements `docs/design/2026-12-18-hostless-group-architecture.md` §12. The 2.2.0
canary was then the only released canary; the hostless replacement has since shipped and the
cutover executed (2026-12-20), as recorded in the status note above.

The top-priority user-facing requirement is **MCP reliability and usability** (the 2026-12-18
84T/work incident: `2.2.1-mcp-ux/vm2-route-lookup-incident.md`, `84t-log-analysis.md`,
`release-checklist.md` M1–M8). A green migration test does not make the candidate releasable:
M1–M8, the real test-group pilot and the operator sign-off are release gates.

## 0. Honest starting state

- The 2.2.0 canary's MCP via the hub is unreliable after ~20:00 CST 2026-12-18; the only live
  change was the documented oracle target retarget to the hub's post-reboot UDP port `58151`.
  No hostless candidate is deployed. `docs/RELEASE.md` and the status document must say this
  until the candidate is installed and proven; a workaround retarget is not a fix.
- The new test group is migrated and rolled back first; group `Local` is migrated only after the
  pilot and this checklist pass.
- Every row records: date, operator/lane, command, exit code, evidence path, result (pass/fail/
  not run). A skipped row is **not run**, not pass. Live canary validation is not run alongside
  heavy builds or full test suites.

## 1. MCP usability gates M1–M8 (release-blocking)

| ID | Requirement | Executable check / expected result | Owner / evidence |
|---|---|---|---|
| M1 | MCP-readable failures: every backend failure (target unreachable, timeout, cancel, refusal, oversize, offline) reaches the DSH client as a documented JSON-RPC error or HTTP-200 `isError` tool result with code, trace, cause, target/tool, `may_have_run` and retry advice; DSH's non-2xx opaque-error mapping is never the user's view; audit keeps the real 5xx/status | Real DSH client shapes against a stopped/unreachable target and over-budget call; response is HTTP 200 MCP error/tool result readable in work DSH (not `CLIENT_HTTP_NOT_IMPLEMENTED`); audit row keeps true status. Evidence from slice 3/O10 + work DSH | slice 3/O10 + Lead; evidence `2.2.1-mcp-ux/`, `slice3/` |
| M2 | Direct one-hop delivery: page `/api/group/mcp` and AI `/mcp/all` reach the target directly; no hub/vm2 relay, no second hop; `/mcp/all` fleet tokens only, page grants only on `/api/group/mcp`; a remote call succeeds with the hub/host process stopped; no per-call 3 s broker cliff; slow (≥4 s)/unavailable lookup gives a fast named error + `Retry-After`, never a hang; cached/direct candidates first | 3-member hostless group; stop the old hub/group-host process; page on A calls B and fleet `/mcp/all` on A reaches B; verify no target forwards to a second device (audit trace); fake 4 s lookup does not 503 a reachable target; all failure responses named with `Retry-After` | slice 3 + O10 + slice 2; evidence `slice3/`, `2.2.1-mcp-ux/` |
| M3 | Session/txn contract: holder-bound sessions/txns (O9); foreign read = `session_not_owned` (not `txn_required`); owner close/diagnostic reads without new txn; stable page-holder across grant renewal; restart hints; idempotent/clear `txn.begin` + session binding; explicit next-action sentences; page never auto-attaches/polls client sessions and backs off with jitter; target refusal rate-limit/cache/audit aggregation | Replay the 84T failure patterns: `session_required`, `txn_session_mismatch`, `txn_ended`/`txn_unknown`, `executed_failure`, `terminal.create refused`, loopback `txn_required`; assert no 1 Hz foreign-session poll storm in audit; page stops/backs off; holder survives renewal | holder-o9 + page-o9 + slice 3; evidence `2.2.1-mcp-ux/`, `slice3/` |
| M4 | Long calls & timeouts: 30/60/630 s class table; caller floors 35/65/640 s; target structured return before gateway; QUIC 900 s idle + 10 s keep-alive (30 s default was the 43 s run/31 s 502 root cause); 43 s `runs.exec` regression; over-budget structured timeout; async run id by 625 s; disconnect/cancel default for `runs.exec` | 43 s `runs.exec` returns its result (no gateway 502); over-budget returns structured timeout before caller floor; async run id by 625 s; keep-alive prevents idle drop; disconnect cancels default; document the 640 s floor + async runs for work/DSH | O10 deadline + slice 3; evidence `2.2.1-mcp-ux/o10*`, `slice3/` |
| M5 | Canary topology retired: no oracle STUN/UDP proxy, no 84T local broker, no hub UDP target file, no reverse-tunnel `/mcp/all` relay in hostless mode; migration removes them at flag day and records the post-cutover topology | Operator checklist from `docs/operations/hostless-migration-runbook.md` §4.7: disable/remove 84T broker task/files, stop oracle forwarder, remove `/home/ubuntu/hub_mesh_target.txt`, remove work `-R 18080`, point work at direct member `/mcp/all`; prove direct call with host stopped; record before/after topology | slice 5 runbook + operator; evidence `slice5/topology/` |
| M6 | Real-work replay + real-browser joined-group leg: `gate:local` joined-group leg against a real hostless build with no host relay; 84T work scenario (terminal + runs + files + browser + long run) exercised; evidence recorded | `npm run gate:local` including hostless joined-group leg against a real hostless build; work scenario script executed; screenshots/traces/evidence saved; fixture legs stay green | page/slice 4 + operator; evidence `2.2.1-mcp-ux/`, `slice4/` |
| M7 | Resource guard: vm2 6 cores/11 GB, zram swap 3.4 GB (heavy swap is a failure signal), `/mnt/build` headroom; ≤2 cargo builds at once, `CARGO_BUILD_JOBS=1–2`, no parallel full suites, clean private targets; record `free -h`/`uptime`/`df -h` around acceptance; builds not concurrent with live canary validation | Run `free -h`, `uptime`, `df -h /mnt/build` before/after each acceptance run; assert serialized runs; record evidence. Build wrapper: `/mnt/build/bin/cargo-slot`, jobs=1 | Lead/all lanes; evidence `2.2.1-mcp-ux/` resource logs |
| M8 | Honest status + rollback: `docs/RELEASE.md`/status truthfully state the canary state (MCP unreliable via hub after 2026-12-18 20:00; hostless candidate not deployed); cutover requires M1–M7 evidence, operator sign-off and a rollback decision | Read `docs/RELEASE.md` and status against the running canary; confirm candidate not deployed; cutover record names rollback option (b) and signs off M1–M7 evidence | Lead/operator; evidence `slice5/evidence.md` |

## 2. Migration and rollback gates (slice 5)

Automated proof has two levels, and only the first is library-level:

- **Library unit tests** — `cargo test -p summrise-device --bin summrise-device group::migration`
  (44 tests at the candidate tip: 24 `tests.rs` + 10 `binding_tests` + 10 `anchor_tests`;
  `slice5-fixes/anchor/migration-tests-run4.log`; the earlier 24-test `slice5/tests.log` is
  superseded)
  exercise the migration library functions directly; no test calls `cli::one_shot` or a CLI
  handler. They cover: bundle shape/determinism/token mapping/allowlist/CPH exclusion/no
  plaintext; missing/mismatched host store and unsafe anchor refusals; per-row validation;
  genesis prepare/sign/build/verify/import/idempotence/tamper; old-host-not-genesis-authority;
  legacy classifier/domain-separation unit tests for old grant/route/control-fact/subkey/old-RPC
  shapes (the `refuse_legacy_target_frame` seam has no production caller yet; the direct-MCP
  parser independently refuses legacy credential kinds — see S5.6); 2.2.0 vs hostless store
  namespace isolation (old host cannot open/authorize hostless, old host records from
  `control/`; hostless store ignores `control/`); legacy inventory/retirement moves only
  authority; anchor keygen/inspect/runtime-dir refusal; recovery rotation/reset, stale prev,
  missing/bad acceptance, wrong anchor, next-generation chain; rollback clean and lossy with real
  `token_revoke`/`token_mint` tombstone expiry, named revocations, hostless-minted lost, rollback
  mismatch.
- **Process-level CLI proof** is `scripts/deploy/hostless-dry-run.sh`, which drives
  `summrise-device hostless-genesis ...` as real processes, parses the actual JSON reports and
  stderr refusal lines (`summrise-device: hostless-genesis <cmd>: <code>: <detail>`), and asserts
  the documented shapes. Final candidate run: 2026-12-19 on a built binary
  (`/mnt/build/target-lead/debug/summrise-device`, built from the `c4857767`/`1e058988` line
  after the genesis-bundle binding and anchor ceremony landed) against the synthetic 2.2.0
  fixture: **exit 0**, evidence
  `/mnt/build/lanes24/lf-evidence/hostless-design/slice5-fixes/dry-run-final.json` +
  `dry-run-final.log`. It covers the pinned `--host-pubkey` refusal (bare `verify-bundle` is a
  usage error), bundle export/verify, genesis build/verify, pre-retirement refusal then retirement
  import, member imports, rollback plan/check, canonical head + chain proof, and the offline
  anchor prepare → sign → verify → wrapper/blob → decode ceremony. The earlier `6d652502`-line
  run (`dry-run.json`/`dry-run.log`) is superseded.
  The dry-run covers the CLI dispatch/report/exit-code path; it is not a substitute for the
  candidate/pilot rerun in S5.1–S5.9.

Rows to execute and record on the candidate/pilot:

| # | Check | Expected | Evidence |
|---|---|---|---|
| S5.1 | Dry run on synthetic fixture (`scripts/deploy/hostless-dry-run.sh --device-bin <candidate>`) | exit 0; bundle verified; pre-retirement import refused `legacy_authority_present`; retirement moved control/secrets/role; 3 member imports; clean rollback plan (5 named tokens); anchor-head + chain proof match genesis; recovery prepare/sign/verify/blob/decode; named + usage refusals. **Run 2026-12-19 on the final candidate-line local binary (built from the final candidate commit; binary sha256 in `dry-run-final.json`): exit 0**, `slice5-fixes/dry-run-final.json` + `dry-run-final.log`; real pilot rerun (S5.2/S5.3) still to record | `slice5-fixes/dry-run-final.json`, `slice5-fixes/dry-run-final.log` (synthetic local run) |
| S5.2 | Real pilot on a new test group (3 members: create/invite/join/partition/recovery/direct MCP with host stopped) | all steps pass; no invite codes in bundle; rollback clean and option (b) exercised; evidence recorded | pilot evidence dir |
| S5.3 | Migrate `Local`: preflight, backup, promote 9VH+84T, anchor keygen/backup, export/verify bundle, co-sign/build/verify genesis, stop old host, import+retire each member, rollback plan/check, topology retirement | each command exit 0; report fields match runbook §3/§4; `v2.2.0` tag/mirror untouched | slice 5 window evidence |
| S5.4 | Rollback clean before hostless admin write | restore backup/reinstall 2.2.0; old host serves; no hostless state used; record. **Residual (P2-6):** `rollback-plan` is hub-data-centric and `rollback-check` is per-directory; the runbook §4.6 mandatory cross-member `anchor-head` comparison (all members' head fence id/epoch == plan `last_hostless_fence`) must be recorded before a clean decision | window evidence + per-member head comparison |
| S5.5 | Rollback option (b) after hostless admin write | restore backup/reinstall; revoke every named pre-cutover token; re-enroll all; every member leaves host mode (old config/credentials removed, old `/mcp/all` host service disabled); fresh hostless retry only after clean rollback-check; hostless-minted tokens lost; no E+1 dependency. **Residual (P2-6):** the same cross-member head comparison applies; divergence is treated as lossy option (b) | window evidence, rollback plan/check, per-member head comparison |
| S5.6 | Legacy authority refused on hostless targets; 2.2.0 cannot open hostless namespace; hostless ignores old `control/`/`group.json`/`group-client.json` | library tests pass: legacy classifier/domain separation and direct-MCP legacy-credential refusals; 2.2.0 cannot open/authorize hostless and hostless ignores old `control/`/`group.json`/`group-client.json`. The `refuse_legacy_target_frame` seam has no production caller (pure classifier only; old remote/group frames rely on retired state/old paths) — do not count it as endpoint proof. Spot-check on real members still required | tests.log, spot-check log |
| S5.7 | Anchor backup/rotation/recovery ceremony | offline seed backup/fingerprint verified; canonical head from honest member/backup (`anchor-head`); stale prev rejected; outgoing anchor signs rotation; new anchor signs next recovery; no raw invite codes/secrets in proposal; acceptance only newly added/re-admitted | tests.log + pilot evidence |
| S5.8 | Canary topology retired and post-cutover topology recorded | runbook §4.7 done; no oracle/84T broker/hub UDP target/reverse tunnel/hub relay in hostless MCP path; direct hub-stopped calls pass; work bridge intact | `slice5/topology/` |
| S5.9 | Fresh invites after cutover; no invite-code reuse/leak | invite flow works; bundle/evidence free of raw codes; re-add requires fresh invite | pilot evidence |

## 3. Existing integration gates (must stay green; not repeated here as host-shaped rows)

Run the repository gates owned by their lanes and record exit codes + evidence paths:

- **O8 headers:** local page anti-framing/CSP/no-store headers on `/`, `/api/*`; regression tests
  (`36f1061c` page, device O8 changes in progress).
- **O9 page stop/backoff/access refusals:** no 1 Hz foreign-session poll; `session_not_owned`;
  restart hints; page fixes `a04959be`; holder ownership/refusal rate-limit (holder-o9).
- **O10 deadlines/cancel/stage timing + 43 s 502:** class table, 30/60/630 s gateway,
  35/65/640 s caller floors, QUIC idle/keep-alive, 43 s `runs.exec`, over-budget structured
  timeout, stage timings, N=16 fanout; o10-wt tests + evidence `2.2.1-mcp-ux/`.
- **Slice 1 state core:** `group::fence` tests; independent security review sign-off of the core
  before merge (R1–R10 fixes re-review); recovery/partition/replay/invite race; caps/compaction.
- **Slice 2 membership/transport:** 3+ member real-process create/join/partition/recovery, direct
  target auth, presence, broker/direct/bootstrap; hostless node tests.
- **Slice 3 direct MCP/audit:** direct page/fleet doors, target token/grant checks, session
  ownership, refusal rate-limit, audit fanout/dedupe/partials; tests for each failure mode.
- **Slice 4 page/product/copy:** `npm run typecheck`, `TZ=UTC npm test`, `npm run build`,
  `scripts/build-web.sh --check`, `npm run gate:local` (real-browser joined-group/hostless leg
  required), `node --test scripts/test-guard.node.mjs`; page state/copy for conflict deadlock,
  invite-cleared warning, explicit token scopes (no "all group machines").
- **Static/brand/release gates:** `node scripts/check-no-console.mjs` (+ its test),
  `check-brand-assets.mjs`, `check-architecture.mjs`, `check-activity-contract.mjs`,
  `doc-gate-map.mjs`, `layout-gate.mjs` if landing changed, monolith ratchet, release-bundle
  tests, 22-asset verification, `verify-release.py`; mirror/pointer remain at 2.2.0 until publish.
- **Rust workspace gates:** `cargo fmt --check`, workspace clippy `-D warnings`, CI device tests
  (or `scripts/check.sh`), console-logic build/check, `cargo xwin check` (compile only; Windows
  lifecycle evidence is CI/operator), low-load reruns isolated when host load >30.
- **Windows lifecycle/upgrade:** install/upgrade/join/retire host-mode config on Windows; setup
  ACL/port behavior; recorded run on CI `windows-latest` or operator evidence.

## 4. Canary and rollback decision record

Before any cutover, record: current canary state (hub MCP reliability, direct checks), the
rollback decision (option (b) selected; clean before writes, lossy after writes; backup location
and restore/reinstall test), and the operator's explicit go/no-go. After cutover, record:
bundle hash, genesis id, group id, nonce, epoch, admin set, last hostless fence, rollback plan,
topology before/after, removed workarounds, M1–M8 + S5 evidence locations, and sign-off. A
candidate that cannot roll back cleanly or cannot do option (b) is **not approved**.

## 5. Required sign-offs

- [ ] M1–M8 evidence reviewed (Lead + operator)
- [ ] Slice 1 state-core re-review and final-candidate independent review
- [ ] Slice 2, slice 3, slice 5, O10 transport, page/O9 reviews recorded
- [ ] Real test-group pilot passed; `Local` migration window passed
- [ ] Windows lifecycle/upgrade + low-load + real-browser gates recorded
- [ ] `docs/RELEASE.md` / status reflect the true canary state and candidate state
- [ ] Operator sign-off and rollback decision recorded; `v2.2.0` tag/mirror untouched
