# Summrise post-2.2.15 iteration plan (2026-12-27)

**Status:** approved and executing (2026-12-27). **Operator decision: one release.** All scopes
below ship in **v2.2.16**; the former 2.2.17 and 2.2.18 sections are workstreams inside that one
release, not separate releases. One source CI, one installer CI, one rollout, one live/R-3
verification, one docs closeout. This file is the approved plan record; the UI/MCP design is
[2026-12-28-one-task-one-thread.md](2026-12-28-one-task-one-thread.md).

**Follow-up (2026-12-29, v2.2.20):** v2.2.20 is a task-list ghost-fix patch on v2.2.19
(replay-marked `/events` tail ignored by AI state, live `operator.tasks_cleared`, authoritative
task-list reconciliation; no protocol or page-layout change); v2.2.19 shipped the 2026-12-29
operator-feedback
pass on 2.2.18: a quiet task thread, first-visit language following the browser,
`清除测试任务 (N)` + `POST /api/local/operator/tasks/clear-tests {}`, and `summrise-ops
release-cleanup` clearing ended test records; protocol, topology, group state and token format
unchanged. The signed 2026-12-20 acceptance remains accepted canary, PARTIAL / WAIVED; see the
[2026-12-29 v2.2.19 addendum](2026-12-29-acceptance-addendum-v2.2.19.md) and the
[2026-12-29 v2.2.20 addendum](2026-12-29-acceptance-addendum-v2.2.20.md).

**Follow-up (2026-12-29, v2.2.18):** v2.2.18 shipped the 2026-12-28 foolproof-pages pass and the
2026-12-29 operator-feedback pass (in-task `操作显示` live card, Chinese `本机工具` drawer,
plain-Chinese refusals, same-version rollback state, refreshed markers); protocol, topology,
group state and token format unchanged. The signed 2026-12-20 acceptance remains accepted canary,
PARTIAL / WAIVED; see the [2026-12-29 addendum](2026-12-29-acceptance-addendum.md).

**Follow-up (2026-12-28):** v2.2.16 shipped as planned. A patch release, **v2.2.17**, then fixed
the four defects recorded against 2.2.16 (device rollback page action, `summrise-ops` account-name
truncation, R-3 terminal `session_id`, policy-fence token notice) and started the optional Phase 3
cleanup. See [../RELEASE.md](../RELEASE.md) and the
[2026-12-28 acceptance addendum](2026-12-28-acceptance-addendum.md).

**Baseline:** `v2.2.15` is published, deployed (hub/9VH/84T) and closed out; all 2.2.15 gates,
live verification, hub rollback drill and docs CI passed. The signed 2026-12-20 acceptance remains
**accepted canary, PARTIAL / WAIVED**; the re-scoped R-3/B1 entry is **PARTIAL** (audit attribution
gaps). Open items: B4 external pilot, E1 landing, E2 signing, E3 macOS, A4/A5 isolation, C2/C5
legacy retirement, D5 diagnostics, D6 soak/perf, C4 Phase 2, device rollback rehearsal.

**Goal:** move the product from a working 2.2.15 canary to a pilot-ready, attributable and
operable release without reopening settled 2.2.15 decisions (read-only workbench, local-first
authority, hostless group, single binary runtime).

**Inputs / specs:**
- `docs/PRODUCT.md`, `docs/design/2026-12-18-mcp-api.md`, `docs/design/2026-12-21-navigation-redesign.md`
- `docs/design/2026-12-27-hardening-plan.md` (Phase 2 list), `docs/design/2026-12-27-acceptance-addendum.md`
- 2.2.15 evidence: `/home/zss/lf-evidence/2.2.15-hardening/EVIDENCE.md` and `R-3-20261227/`
- This plan's architecture review: R-3 attribution, operator boundary, isolation/signing, legacy
  dual paths, diagnostics and release tooling.

## 1. Operating principles

1. **One theme per release**, canary first, same gate sequence every time: source CI -> installer
   CI -> artifact/mirror/pointer -> rollout -> live verify -> D2 -> rollback check -> cleanup ->
   docs closeout -> evidence. No mixing unrelated features.
2. **Additive contracts only** unless a migration is separately approved and rollback-safe. No MCP
   protocol-version change, no group-state/schema/token-format migration for 2.2.16. Audit fields
   are additive and old rows/pages must keep parsing.
3. **No workbench controls return.** The AI workbench stays read-only; operator authority lives
   outside it (tray/menu, local operator API/CLI, local page routes).
4. **Decisions before code.** Product trade-offs (approval surface, remote break-glass, sandbox
   scope) are recorded as dated design decisions; unrelated implementation does not silently pick
   one.
5. **OWNER items stay explicit.** No fake completion; every unrun item is listed as OWNER/Phase 2
   with its evidence gap.
6. **Verification is productised.** Move the D2/live/rollback scripts from per-release evidence
   roots into versioned tooling (C4 Phase 2) so gates do not drift between cycles.
7. **One token per concurrent client is the operating rule** until client-scoped holders exist;
   the release probe must not reuse the DSH token.

### 1.1 Default decisions adopted for this plan

So this is one complete plan rather than a series of blocking questions, the recommended default
for each product trade-off is adopted unless the operator objects before that workstream starts:

- **Approval (v2.2.16 workstream): Option A** — the read-only workbench has no approval surface; the current
  page's `ask_tools`/`browser_actions=ask` path stays fast-fail and is documented as a deprecated
  compatibility path (legacy approval-capable `/events` viewers remain for old pages/API/tests);
  default policy is allow + A1 break-glass + audit. No new approval UI.
- **Remote break-glass (v2.2.16 workstream): Option A** — local-only operator authority stands; operational
  prerequisites (local desktop/CLI/local page access) are documented; page-holder destructive
  remote calls are narrowed or explicitly policy-gated with clear audit naming. A scoped remote
  break-glass is a later design only if the pilot requires unattended recovery.
- **E2a internal-trust signing (v2.2.16): adopted** — free, CI-automated internal Authenticode;
  public trust (E2b) is deferred to pilot preparation and remains an OWNER decision.
- **Plugin scope (v2.2.16 workstream): first-party/operator-installed only** until the A4/A5 sandbox and
  browser-profile isolation design is accepted; no third-party plugin marketplace before that.
- **OWNER timing:** B4 external pilot, E1 landing deploy, E2b public-trust signing, E3 macOS and
  E4 cadence are scheduled after v2.2.16 and do not block this release. They still require the
  operator when they run (identity/billing/acceptance/landing).

Any of these defaults can be changed by the operator at any time; changing one does not stop
unrelated workstreams.

### 1.2 Who this is for, and what "just right" means

**Primary user now:** one owner-operator running AI on their own Windows machines (this operator
first, then an external pilot operator). Not yet: a plugin marketplace, multi-tenant operators,
or a federation of unrelated organisations.

**The job the product does:** connect an AI client, let it do real work on the machine, watch it,
stop it, see who did what, and recover if something goes wrong. The product is "just right" when
an owner can answer five questions without reading a manual:

1. **Connect** — install and connect DSH quickly, with a clear trust status.
2. **Work** — the AI completes a real task with the tools it needs.
3. **Watch / stop** — the owner sees live work and can stop it from outside the AI workbench.
4. **Explain** — after the fact, the owner can tell which client did what, on which task, in under
   a minute (2.2.16 A).
5. **Recover** — a bad release or a bad task can be taken back to the last good state.

**Feature restraint (binding for this plan):** every change must serve one of those five
questions or remove a concrete failure/risk. A new feature, product noun or protocol is not a
roadmap item by itself. Prefer removing or merging a path over adding one; the default answer to
"should we add this?" is no. Anything that fails this test goes to §11 Parking lot, not into a
release. The distributed/ecosystem ideas from the 2026-12-27 discussion are parked there; they
are not part of v2.2.16.

## 2. Release train

| **v2.2.16 (single release)** | Attribution, Trust, Simplify & Pilot-ready | **A.** R-3 client/task/audit attribution, client-scoped task binding, auto-task hygiene; **B.** E2a internal-trust Authenticode signing; **C.** one task / one thread UI, settings consolidation, page access + invite code/QR, AI client hard contract + caller UX P0/P1; **D.** no-approval operator path, page-holder destructive narrowing, device rollback; **E.** C2/C5 legacy retirement, A4/A5 isolation design + first enforcement, group transport decision, pilot kit, C4 release tooling | R-3 rerun PASS with attribution; internal-signed installer/payload; page redesign live with one-task thread + page access; hard contract enforced + DSH compliant; legacy paths retired/deprecated with date; isolation first enforcement; all gates green; rollback target 2.2.15 |
| **OWNER / post-release** | Pilot & Public | B4 external pilot; E1 landing deploy; E2b public-trust signing (SignPath Foundation or Azure Trusted Signing); E3 macOS; E4 cadence; operator acceptance | operator sign-off or renewed waiver; landing live; public-trust artifact verification; pilot report accepted |

## 3. 2.2.16 — Attribution & Trust (first; starts immediately)

### 3.1 Workstream A — R-3 attribution and task ownership

**Outcome:** every group-scope call row carries the calling client identity (`client_name`,
`client_version`, stable `client_id`) and `task_id`; `run_id`/`session_id`/`txn_id` are populated
when the call has them; two concurrent client processes sharing one fleet token do not join each
other's tasks; bare read-only AI calls no longer leave long-running auto tasks; a real DSH R-3 run
can be recorded as PASS under §4 of the addendum (the signed 2026-12-20 R-3 row itself stays
NOT RUN).

**Primary files:** `device/device/src/entry/mcp/aggregate.rs`,
`device/device/src/group/direct_mcp/{audit.rs,caller.rs,exec.rs,frame.rs,tests.rs}`,
`device/device/src/mcp/{audit.rs,call.rs,task_lifecycle.rs,dispatch.rs}`,
`device/device/src/mcp/tests/task.rs`, and the 2.2.16 evidence/acceptance files.

- [x] **A1 — Additive audit contract (tests first).** *(done 2026-12-27; R1)*
  Add `client_id`, `client_name`, `client_version`, `task_id` to `GroupAuditRow`/`RowFacts` in
  `group/direct_mcp/audit.rs` with serde defaults; assert old serialized rows still deserialize
  and the page parser tolerates the new fields. Add failing tests in
  `group/direct_mcp/tests.rs` for a target row and a caller row carrying the new fields.
- [x] **A2 — Client hint: headers to audit.** *(done 2026-12-27; R1; header-only on the enforced AI doors)*
  Define optional headers accepted on AI doors: `X-Summrise-Client-Id` (stable, bounded
  `[A-Za-z0-9._-]{1,64}`), `X-Summrise-Client-Name`, `X-Summrise-Client-Version` (bounded/sanitised
  with the existing `ClientAttribution` rules). Parse them at `/mcp/all`
  (`entry/mcp/aggregate.rs`) and the local `/mcp` AI door; carry them through the fleet/forward
  path and into the target request. They are **display attribution only, never authorization**;
  absent/invalid headers fall back to today's token-derived label. Update the raw-door client
  policy comment/tests so a raw `_meta.summrise.client` claim remains ignored while the verified
  fleet/token client claim is recorded with its source. Tests: header values appear in caller and
  target audit rows; malformed headers do not refuse the call; no header -> old output unchanged.
- [x] **A3 — Extract run/session/txn ids from tool results.** *(done 2026-12-27; R1)*
  Extend result extraction (`exec.rs` / group diagnostic helpers) to read the JSON content of
  `runs.exec` (accepted and completed envelopes), `terminal.create` (`id` -> `session_id`) and
  `txn.begin` (`txn` -> `txn_id`) as well as structuredContent. Tests must prove the R-3 long and
  short runs get their `run_id` and a terminal row gets its `session_id` in the audit row.
- [x] **A4 — Record the resolved target task id.** *(done 2026-12-27; R1)*
  Make the target execution path expose the task it actually resolved (including an auto task
  created for that call) to `ExecOutcome`/the group row writer, without a second task lookup that
  could race. This is the only way the `role: target` row can name `task_id`; the caller row may
  leave it `None`. Add tests for "task exists -> row has task_id", "no task/refused -> null".
- [x] **A5 — Client-scoped task binding.** *(done 2026-12-27; R1; fleet-token holder includes `#<client_id>`, the install holder stays connection-scoped)*
  When `X-Summrise-Client-Id` is present, include it in the task-resolution holder identity for
  fleet/AI calls (auth remains the token); absent header preserves today's holder exactly. Tests:
  two client ids using one token get separate tasks; a call with no client id keeps the legacy
  holder; a task started with client id X is not visible/attachable by client id Y. Do not change
  group-state or token schemas.
- [x] **A6 — Auto-task hygiene.** *(done 2026-12-27; R1; the v2.2.16 hard contract later removed auto tasks from the AI doors entirely)*
  Bare calls to the small read-only ambient set (`state.get`, `runs.list`, `runs.get`,
  `runs.status`, `plugins.list`, `task.list`, and the other session-free reads agreed in the
  task's own test list) must not leave a running auto task; calls that need a task/session
  (`runs.exec`, terminal, files writes, browser actions) keep current behavior. Extend
  `task_lifecycle.rs`/`call.rs` and `mcp/tests/task.rs`. Acceptance: after `state.get`,
  `runs.list` and `plugins.list`, `task.list` has no new running auto task; existing live-follow
  and session tests stay green.
- [ ] **A7 — R-3 rerun and evidence.** *(release window; the DSH headless `r3` profile and audit-window script are prepared; the run happens after rollout)*
  Configure the DSH MCP profile with the new headers (client id `dsh-local`, name/version from the
  actual DSH install); give the release probe its own client id (and ideally its own fleet token),
  not the DSH token. After the 2.2.16 rollout, rerun R-3 on 84T: task begin/end, terminal, files,
  short+long runs, live workbench, and the audit checks above. Assert: every in-window R-3 audit
  row has client name/version, task_id on target rows, run/session ids where applicable; no
  concurrent probe call appears in the R-3 task sessions; no 502/timeout/refusal. Save the new
  evidence and update the addendum R-3 block to PASS only if every item holds; otherwise record
  the remaining gap (no partial PASS).
- [x] **A8 — Contract docs and gates.** *(docs and tests updated; the release ritual's gates run before the release commit)*
  Update `docs/design/2026-12-18-mcp-api.md`, `docs/CONNECT-MCP.md` and the client-attribution
  section to document the headers, display-only semantics and "one token per concurrent client";
  update release notes/acceptance evidence. Run Rust fmt/clippy/tests, page tests if the audit
  page parser changes, static/doc gates, and the 2.2.16 release ritual.

### 3.2 Workstream B — E2a internal-trust Authenticode (free, automated)

**Outcome:** the Windows payload exes and `SummriseSetup-*.exe` are Authenticode-signed in CI by
an internal code-signing certificate; managed devices trust the root; no per-release operator
action. **Public trust (E2b)** — SignPath Foundation (free OSS, one-time application) or Azure
Trusted Signing (paid) — is deferred to pilot preparation and remains OWNER.

- [x] **B1 — Certificate design and one-time approval.** *(done 2026-12-27: RSA-4096 internal root + leaf, decision in [2026-12-27-e2a-internal-signing.md](2026-12-27-e2a-internal-signing.md); private material stays outside the repo/evidence)* Generate an internal root CA (offline
  key) and a code-signing leaf, or a self-signed code-signing leaf if the team prefers the
  simpler shape; fixed subject; limited validity with a renewal runbook; keep the PFX/password
  out of git. Record the decision and owner approval for adding secrets and installing the root.
- [ ] **B2 — CI wiring.** *(secrets `WINDOWS_SIGNING_PFX` / `WINDOWS_SIGNING_PFX_PASSWORD` are set on `SilasVale/summrise` and the hooks are in `installer.yml`; the signed installer build itself happens at release)* The hooks already exist in `.github/workflows/installer.yml` and
  `scripts/publish-canary.bash`; add `WINDOWS_SIGNING_PFX`/`WINDOWS_SIGNING_PFX_PASSWORD` GitHub
  secrets and verify the payload (launch/device/helper/Desktop exe) and Setup are signed before
  leaving the job. Do not put keys in the repo or logs.
- [x] **B3 — Verification in CI.** *(done: root `.cer` committed, `scripts/check-e2a-signing.mjs` gates the wiring, and `installer.yml` imports the root into the runner's `LocalMachine\Root` and runs `signtool verify /pa /all /v` plus the embedded signer-subject check on launch/device/helper/ops/ops-bootstrap/Desktop/Setup; the no-cert branch stays for unsigned builds; actual CI output at release)* Publish the root public cert with the evidence/release tooling;
  on the ephemeral Windows runner import it and run `signtool verify /pa /all` (or
  `Get-AuthenticodeSignature` with an explicit status assertion) on all signed exes and the Setup;
  fail the job if any is unsigned/untrusted. Add a negative test or check that the "no cert"
  branch still works for local builds.
- [ ] **B4 — Managed-device trust root.** *(release window: `rollout216.py` / `e2a_trust.py` through native `summrise-ops cert install-root` + `trust verify`)* Install the root in Trusted Root/Trusted Publishers on
  9VH and 84T (and the operator's Windows machine if used for verification) via an approved admin
  script; verify the publisher on a downloaded Setup and on the installed payload. This is a
  one-time security decision; external machines do not trust the root.
- [ ] **B5 — Release record honesty.** *(docs/PILOT/CONNECT-MCP/PRODUCT state internal-trust only; `docs/RELEASE.md` is updated by the post-release closeout)* Change the release record from "unsigned" to
  "internal-trust signed (E2a); public trust (E2b) open; SmartScreen may still warn without the
  root"; keep the R1/D2 waiver wording accurate; update `docs/RELEASE.md`, `docs/PILOT.md`,
  acceptance/addendum notes and the evidence. E2b choice (SignPath Foundation vs Azure Trusted
  Signing) is recorded as an OWNER decision with the trade-offs, not silently assumed.

### 3.3 2.2.16 release gates

- [ ] Source CI, installer CI, artifact extraction/verification, mirror/pointer, `verify-release`,
  rollout hub/9VH/84T, live verify, D2, hub rollback check (2.2.15 -> 2.2.16), cleanup, docs
  closeout, evidence — same gates as 2.2.15.
- [ ] Add the R-3 attribution assertions to the release checklist; save `R-3-<date>/` under the
  new release evidence root.
- [ ] Do not touch 9VH/84T after the final cleanup; rollback target is 2.2.15.

## 4. Workstream: Simplify & Recover (ships inside v2.2.16)

Removal, recovery and the one-task/one-thread UI. The only new surface is the simplified page
designed in [2026-12-28-one-task-one-thread.md](2026-12-28-one-task-one-thread.md); no approval,
pause, takeover or chat-input control is added, and no new product noun is introduced.

- [x] **A — One clear operator path (execute the §1.1 Option A defaults).** *(done 2026-12-27: the 2.2.16 page renders no approval/policy editor; old `DAccess` is unmounted on the product path; A2 fast-fail and the outside-the-workbench stop/resume stay; legacy `/events` viewers remain for old pages/tests)* The read-only
  workbench has no approval surface; no out-of-workbench approval surface is added. Make that
  the single documented story: `ask_tools` / `browser_actions=ask` on the current page fails
  fast with `approval_unavailable` and is documented as unsupported/deprecated; remove ambiguous
  "awaiting approval" / pending language from current docs and current-page warnings. Legacy
  approval-capable `/events` viewers remain for old pages/API/tests but are not the product path.
  Operator authority is the existing outside-the-workbench stop/resume (tray/menu,
  `scripts/operator-stop`, local operator API). Update `docs/PRODUCT.md`, Access, A2 row and
  acceptance text. No ADR expansion: the default is adopted; object only if you disagree.
- [x] **B — Remote recovery stays local-only, with the edge narrowed.** *(done: local-only recovery documented; `GroupPolicy::default().allow_member_destructive` is now false and the `Local` canary is set false in the rollout via `policy-216.py`; page-holder audit names the actor; see [2026-12-28-isolation-and-trust.md](2026-12-28-isolation-and-trust.md))* Document the operational
  prerequisite (interactive desktop, local CLI, or local page access) for unattended machines;
  narrow or explicitly policy-gate page-holder destructive remote calls
  (`member_page_destructive`) with clear audit naming. Do not build a remote break-glass feature
  in this release; promote it from §11 only if a real pilot needs unattended recovery.
- [ ] **C — Device rollback path and drill.** *(path implemented: `GET /api/local/update` + `POST /api/local/update/rollback` with verified sidecar/pointer handoff and duplicate-POST dedupe, wired into the 更新与回滚 tab; the 9VH/84T drill runs in the release window)* Review the existing `device/launch` rollback/swap
  primitives; make a supported device rollback (v2.2.16 -> previous) that does not require
  re-running Setup if feasible; rehearse on 9VH/84T. If it still requires an older Setup, record
  it as an OWNER window and run the prepared rehearsal with the operator.
- [x] **D — One task, one thread + page access + AI hard contract.** *(implemented 2026-12-27: two-rail page, one-task/one-thread home, four settings tabs, overlay, DSH connect copy, invite/QR, hard contract + SOP + work badge; live evidence in the release window)* Implement the approved UI
  design (2 rail: 工作台 / 设置; home thread; settings tabs; live workbench overlay; page-managed
  DSH connect and 接入别人 invite + QR; read-only page, stop in tray/CLI), the AI client hard
  contract (§5.3 of the design) and caller UX P0/P1 (short instructions, executable errors, task
  work badge, summaries/handles; annotations/async/idempotency retained). The page's DSH connect
  and rollback routes are local page APIs; the AI doors enforce the contract before side effects.

## 5. Workstream: Retire & Pilot-ready (ships inside v2.2.16)

Removal first: the legacy paths are retired before any new isolation capability is considered.

- [x] **C2/C5 legacy retirement (first).** *(done 2026-12-27: inventory, owners, deprecation date 2026-12-28 and removal gates in [2026-12-28-legacy-retirement.md](2026-12-28-legacy-retirement.md); the retained legacy modules are unmounted/deprecated with explicit removal gates, not deleted in this release)* Inventory the retained legacy hub-entry/public-console,
  approval viewer and allowlists; remove or mark deprecated with owners and a date; update docs
  and gates. This is the main feature of the release: less code, fewer paths, one product.
- [x] **A4/A5 design + first enforcement.** *(done 2026-12-27: fresh per-launch browser profiles pinned in tests, operator-only unsandboxed plugins with the page warning, page-holder destructive default false; design + residuals in [2026-12-28-isolation-and-trust.md](2026-12-28-isolation-and-trust.md))* Browser-profile isolation and plugin trust/sandbox
  design (signed allowlist or low-privilege process, egress rules); first enforcement in the
  product; keep operator-only installation; no third-party plugin marketplace before an accepted
  design (parked in §11). Do not expand into a sandbox rewrite in this release.
- [x] **Group transport readiness.** *(decision: keep the accepted topology, record partition/rejoin/failover and the residual; see [2026-12-28-isolation-and-trust.md](2026-12-28-isolation-and-trust.md) §4 and the pilot runbook)* Decide whether vm2 broker/relay and oracle STUN stay as
  accepted residual or become configurable/self-hostable; document partition/rejoin and failover;
  include in the pilot runbook.
- [x] **Pilot package update.** *(done: `docs/PILOT.md` refreshed for v2.2.16 with the hard contract, one-task page, invite/QR, E2a/plugin/browser trust, rollback and the R-3 slots)* Refresh `docs/PILOT.md`, add the E2a=internal-trust warning and
  E2b public-trust status, R-3 PASS evidence (if achieved), and the device rollback runbook. Do
  not add a diagnostics bundle unless a pilot asks for it.
- [ ] **C4 Phase 2 release tooling (internal only) — partial.** *(the versioned page-marker table, `tools/release/page-markers.json`/`page-markers` and their tests are in the repo; the credentialed live-verify, D2 browser and rollback-drill drivers remain in the per-release evidence package because they carry host paths/operator windows — recorded in `tools/release/README.md`)* Move only the checks rerun every release
  (`live_verify`, D2 device-browser, rollback drill) from per-release evidence roots into
  versioned repository tooling with their own tests. No product surface.

## 6. OWNER / external (not Lead-executable)

- [ ] **B4 external pilot** — recruit an independent operator/machine, run R-3 + one-week soak,
  record operator sign-off or renewed waiver.
- [ ] **E1 landing deploy** — separate manual dispatch; verify live index/preview/OG.
- [ ] **E2b public-trust signing** — choose SignPath Foundation (free open-source, application
  required) or Azure Trusted Signing (paid, identity required); both need one-time operator
  involvement; then enable the same CI hooks.
- [ ] **E3 macOS** — support and Apple signing/notarization decision (Apple Developer Program is
  paid).
- [ ] **E4 release cadence** — agree the canary cadence and acceptance-review rhythm.

## 7. Owner gates (defaults already chosen; no blocking questions)

The plan proceeds on the defaults in §1.1. These are the only points that need the operator at
the moment they are reached, because they involve accounts, identity, payment, legal acceptance
or a security-trust decision:

1. **E2a one-time items (before 2.2.16 rollout):** adding the two GitHub signing secrets and
   installing the internal root on 9VH/84T. The direction is adopted; without this the 2.2.16
   release can still ship Workstream A and leave B4/e2a trust-root verification for a follow-up
   patch, but B1-B4 then remain marked pending rather than done.
2. **Acceptance sign-off / pilot (after v2.2.16):** B4 external pilot, E2b public trust
   (SignPath Foundation vs Azure Trusted Signing), E1 landing, E3 macOS, E4 cadence. These are
   OWNER items; no action is needed while v2.2.16 runs.
3. **Objection window:** if the operator disagrees with any §1.1 default (approval, remote
   break-glass, plugin scope), say so before that workstream starts; otherwise the plan proceeds
   with the recommended default. No need to answer each one separately now.

## 8. Verification and release ritual (every iteration)

- Source: Rust fmt/clippy/tests (`CARGO_BUILD_JOBS=2`, isolated target), `cargo xwin check`,
  page typecheck/tests/build/`build-web.sh --check`, desktop typecheck/tests, static gates.
- CI: source CI all five jobs; installer CI both jobs; artifact verification; mirror/pointer;
  `verify-release`; candidate check; hostless-origin/copy/gate checks.
- Deployment: backup, hub switch, 9VH/84T rollout (browser engine running -> F3 proof), data/ACL/
  key checks, page/panel/desktop checks.
- Live: live verification (A1/A2/A3, C2, diagnostics, device state/page/encoding/follow), D2
  headless browser on both devices, hub rollback drill (device when supported), cleanup with
  `running_after=[]`/`leaked=[]`, no MCP calls after cleanup.
- Closeout: docs closeout, docs CI, evidence package with `EVIDENCE.md`, acceptance addendum
  status without rewriting the signed 2026-12-20 verdict.
- Every gate records a real exit code/result; a pass line alone is not proof.

## 9. Risks and mitigations

| Risk | Mitigation |
|---|---|
| Client-scoped holder changes break existing task/session ownership | Additive header only; absent header keeps today's holder; tests for legacy and new; no group-state schema change |
| Client claims are mistaken for authorization | Display-only; never used in authorization decisions; record source; sanitize; tests assert a claimed client cannot gain access |
| Internal root installation becomes an unmanaged trust anchor | Offline root key, documented subject/validity, managed devices only, renewal/revocation runbook; E2b public trust remains explicit OWNER decision |
| Approval/remote-break-glass decisions stall the release | Defaults are recorded in §1.1 and the design; implement them; no new approval UI or remote break-glass |
| Plugin sandbox scope expands into a rewrite | Keep operator-only install; land a design/threat model and first enforcement only; no third-party marketplace before acceptance |
| Evidence/verification tooling drifts again | C4 Phase 2 moves live/D2/rollback checks into the repo; each release reruns them |
| Auto-task hygiene breaks live observation | Keep tasks for runs/sessions; only session-free reads skip auto-task creation; run full session/live tests |

## 10. Execution (single release, 2026-12-27)

1. R1 (A1–A6 attribution), the E2a signing workstream (B1–B5, secrets set, root cert) and the UI
   one-task/access workstream run first; the host exposes only a small number of concurrent
   implementers.
2. R2 (hard contract + caller UX P0) follows R1 on the same MCP/audit modules; the page's rollback
   and connect endpoints (local ops) are implemented beside it.
3. R3 documents the A4/A5 isolation first-enforcement, group transport decision, pilot kit and the
   legacy-retirement/deprecation inventory; C4 reusable release checks move to `tools/release/`.
4. One release branch commit set on `main`: gates (Rust/page/desktop/static) -> source CI ->
   installer CI (E2a signed + verified) -> artifacts/verify-release -> mirror/pointer -> hub +
   9VH/84T rollout -> live verify -> R-3 rerun + D2 -> device rollback drill -> hub rollback check ->
   cleanup -> docs closeout -> docs CI -> evidence/EVIDENCE.md.
5. The signed 2026-12-20 acceptance remains **accepted as canary, PARTIAL / WAIVED**; the addendum
   records the v2.2.16 evidence without rewriting that verdict. OWNER items stay explicit.

---

**Execution note (operator decision):** all scopes ship in **one release, v2.2.16**. A7/R-3, B4
and the rollback/drill checks run in that release's rollout window. The former 2.2.17/2.2.18
labels above are workstream names only; there are no separate releases or CI runs for them.

## 11. Parking lot (not planned)

The distributed and creative ideas discussed on 2026-12-27 are recorded in
[2026-12-28-parking-lot.md](2026-12-28-parking-lot.md). They are **not commitments and not scheduled**:
Task Mesh, task handoff, capsules/checkpoints, task contracts, subcontracted tasks, witness
quorums, node attestation, dead-man switches, portable agent passports, public task receipts,
AI-operations insurance, MCP firewall, fleet mission control, signed runbook packs, policy lab
and time machine. D5 diagnostics and the third-party plugin marketplace are parked here too.

A parked item becomes a roadmap candidate only when all three hold:

1. a **named** user in a real pilot has the problem (not "the ecosystem might want it");
2. it answers one of the five questions in §1.2;
3. we can say what existing path it removes or what we will **not** build instead.

Until then the answer is no. A pilot requirement gets the smallest visible behavior as an
experiment, not a platform.
