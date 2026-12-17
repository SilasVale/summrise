# Local-first page and self-hosted group: current status and handoff

**Status as of 2026-12-17 ~22:05 CST.** This is the living status document for the 2.2.0 local-first
work. Slice 1 (local page, local MCP door, desktop shell, brand, landing, static gates) is finished,
gated and committed on `main` as `d86a90e8` (`4e44ad5e` + slice 1); the landing is deployed
(`0d46451d…`) and verified live. The slice-2 group work is preserved only on the snapshot branch
`wip/lf-snapshot-20261217` and is **not** on `main` or in the clean slice-1 tree. The next session
starts with slice 2. 2.2.0 itself is not released or deployed; see §2.3.

**Read first:** [PRODUCT.md](../PRODUCT.md) (the product statement), the approved architecture
[2026-12-17-local-first-group-architecture.md](2026-12-17-local-first-group-architecture.md), the
acceptance checklist [2026-12-17-local-first-acceptance.md](2026-12-17-local-first-acceptance.md),
and [docs/README.md](../README.md) for which documents are current and which are historical
records. Old designs, the 2.1.0 release notes and the M6 deploy runbooks are **records, not current
instructions**.

## 1. What the operator decided (2026-12-17)

- The product is local-first: one **local page** on each machine's loopback origin, with **Machine**
  (six tabs) and **Fleet** only when the machine belongs to a group. No login, no operator token, no
  session cookie, no public console origin. The local OS account and the loopback/same-origin gate
  are the operator boundary.
- The group is self-hosted: one group host on the operator's private network (for the 2.2.0 canary,
  `vm2`), existing machines join with their existing device identity, and group control travels over
  the existing **mesh RPC** (no private HTTP group API, no new nginx vhost in this phase).
- **2.2.0 canary v1 scope (confirmed):**
  - host: `vm2` migrated from the 2.1.0 hub to the group host; private listener stays loopback-only;
  - members: `DESKTOP-9VH92BJ` (9VH) and `DESKTOP-84T3LIN` (84T) join as existing workspace devices;
    `DESKTOP-CPH4KB2` stays untouched; the 84T `work.saisi.online` bridge is not touched;
  - desktop **Create a group** is deferred: a plain install answers `409 group_host_required`;
  - fresh-device enrolment is deferred (`not_enrolled` is the explicit error);
  - host-private `/mcp/all` is deferred; the **local** `/mcp/all` gateway stays;
  - page remote MCP uses a host-minted short-lived grant bearer (60 s one-shot grant via
    `ControlRole::mint_grant`, not the 1-hour-minimum token store) — Lead OK given;
  - `mcp.saisi.online` / `console.saisi.online` remain only as transitional legacy until canary
    acceptance; console teardown (`:443` default-deny guard first) comes after the canary.
- `2.1.0` draft `486080015` and tag `v2.1.0` are **HELD and obsolete**; their evidence is marked
  `OBSOLETE`. Do not publish, deploy or reuse them. 2.2.0 is the target.
- Brand: **all icons and logos are the LIGHT variant** — white rounded tile `#FFFFFF`, ink border/S
  `#121214`, orange arc `#e8590c` (canonical `device/console-page/web/src/logo.svg`). Do not
  reintroduce the dark ink tile or the legacy terracotta/sunrise mark.
- Process: no "at least 24 subagent lanes" requirement (removed 2026-12-17) and no mandatory 8-step
  autonomous loop. Lanes are used only as the work needs; lightweight discipline applies: read the
  current tree before editing, run the relevant gates and read exit codes, commit only logically
  complete states, never commit a broken tree.

## 2. Current state

### 2.1 Slice 1 — finished, gated, committed (`d86a90e8`) and pushed; landing live (`0d46451d…`)

| Area | State | Evidence / notes |
|---|---|---|
| Local page | `dist/index.html` sha256 `f44e6b595f86…`, 1,554,234 B; typecheck exit 0; full `TZ=UTC npm test` **183 files, 4321 passed, 2 expected fail, exit 0**; `npm run build` exit 0 | `gate:local` **PASS** (all fixture legs: local, unreachable, fleet-error, joined, member; 18.8 s) and the **real-device leg PASS** (`--only real --device-bin target-final-gates/debug/summrise-device`, 3.5 s: onboarding, six tabs, real pty marker read back through `POST /api/local/mcp`, local-only refusals; evidence `lf-evidence/slice1-final/real-gate/`, log `slice1-real-gate4.log`). Three real-leg harness bugs were fixed while running it (`state` null before setup, chip caret in `innerText`, binary embedding an older dist — rebuild the binary before running). Evidence `/mnt/build/lanes24/lf-evidence/slice1-final/` (and canonical `lf-evidence/local-gate/`) |
| Local page a11y/copy fixes | Skip link is the first Tab stop on onboarding + shell (focuses `main#main`, hash unchanged); `.page-kicker`/shared text accent inside the local scope is `#b84307` (5.46:1); local Machine/Services copy no longer says "console"/"fleet read"; unnamed Tools/Access checkboxes have `aria-label`; narrow 760 px rail buttons have aria-label/title; Access epoch is a readable time; Activity shows `Yesterday`/date markers; avatar menu is a disclosure with Escape + `aria-expanded`; group panel opens on Close | Independent audit on the final dist (`slice1-final/audit/`): 18 states, `unnamed=0`, `failText=0`, `overflow=0`; 27 checks 22 pass / 5 explained (2 old global-one-`aria-current` heuristic now that each nav group carries one, 3 pre-existing audit false-positive/harness artifacts documented in the page report). Fixture capture 20 PNGs, checks **52/52** |
| Boot / probes | On `/`, boot resolves `/session` first: `scope:"local"` mounts `App` with that session and skips `/entry/identity?nonce=…` and `/api/panel/bootstrap`; hub/legacy boot unchanged. `DeviceEnrollForm` is hidden/local-guarded so it cannot mint a panel token on the local page | `main.local.test.tsx`, `deviceLocal.test.ts`; gate rejects requests to either retired probe |
| Aria / route contract | Workspace tab strip carries `aria-current="page"` (no `data-active`); rail Machine nav and workspace strip each have exactly one current tab; Fleet pages assert none; `gate-local` asserts the strict contract | `gate-local.mjs`; `App.test.tsx`, `LocalApp.test.tsx` |
| Local MCP | `POST /api/local/mcp` landed: raw JSON-RPC, same-origin/loopback gate, no token, 8 MiB, Owner/install authority; local `/session` carries `name`+`version` without cookie; `/mcp` install-token door unchanged | `device/device/tests/local_mcp.rs` 3/3 (real boot), `local_entry_scope.rs` extended (real boot); full CI cargo test set **3696 passed, 0 failed, 1 ignored** across 90 test binaries; clippy `-D warnings` clean; fmt clean; `cargo xwin check` exit 0 (needs `WINDRES=/usr/bin/llvm-windres`) |
| Desktop shell | Local-only main window, native Windows titlebar, 4-item tray, Help menu; all three window first-frames and the host/offline documents use white `#ffffff`; `host.html`/`offline.html` inline the light SVG mark (terracotta removed) | desktop typecheck exit 0; `npm test` **230/230**; `icon-facts.test.mjs` 5/5; `installer_upgrade` 20/20; real Windows interactive behavior is **not yet tested** |
| Brand | All device icons are the light mark: installer `summrise.ico` 9 PNG entries (16..256), desktop `icon.ico` 7 entries (16..256) + `icon.png` 256, console-page `icon-16/32/128.png`; cross-tree gate passes 9 assets | `/mnt/build/lanes24/lf-evidence/brand-light/README.md` (+ `verify.log`, `manifest.json`, `assets.sha256`, `previews/`, `tests/`); `node scripts/check-brand-assets.mjs` ok |
| Landing | Favicon `landing/public/assets/favicon.f14f542bed.svg` (light, content hash), OG `landing/public/assets/og.3d3c9fb2a7.png` (1200×630, re-rendered light card); `manifest.json` + `index.html` rewritten; old favicon/OG gone; `landing/README.md` + root `README.md` current | `landing/check.mjs` ok (127 strings, 26 contrast pairs, 4 non-text); `check.test.mjs` 4/4; layout gate 3 cells / 0 failures; fingerprint 0 renamed twice; landing `check.test.mjs` now wired into CI's `landing` job and pre-push. **Deployed** 2026-12-17T13:58Z as worker version `0d46451d-0a99-495a-8b00-f35bb20de6c4`; live index byte-identical (`sha256 c783accc…`), live favicon/OG hashes match the tree, old hashes 404, 0 console refs (`lf-evidence/landing-redeploy-light-verify.txt`) |
| Static gates | `scripts/check-no-console.mjs` and `scripts/check-brand-assets.mjs` are finished: 5 no-console rules scan 1038 files / 11 surfaces for the retired console/login/token/sign-in signals (0 violations, 19 scoped legacy-hub exemptions, stale exemption fails); brand gate decodes 9 assets for the light tile/ink S/orange arc, sizes, byte identity, content hashes, manifest and index references, rejecting dark tile/legacy sunrise/terracotta | 26 new `node:test` regressions pass; wired as 4 single-line `device`-job steps in `ci.yml` (+ `landing/check.test.mjs` in the `landing` job) and into `scripts/pre-push-gates.sh`; `doc-gate-map` 77 refs / 16 gates wired; `check.sh` discovers the steps |
| Docs | AGENTS/OPERATIONS/ARCHITECTURE/status updated to the slice-1 truth; 2026-12-17 cleanup record in §5 | `node scripts/doc-gate-map.mjs` ok; `doc-gate-map.test` 12/12; static gates (`check-architecture`, activity contract, c6-contract, monolith-ratchet) pass |

**Slice-1 gates run on the final tree (logs under `/mnt/build/lanes24/`):**
`slice1-workspace-tests1.log` (full CI 18-crate cargo test set, EXIT 0), `slice1-clippy1.log`,
`slice1-release-tests.log`, `slice1-xwin-check2.log`, `slice1-real-gate*.log`, and
`/mnt/build/lanes24/lf-evidence/slice1-final/` for the page (typecheck/test/build/gate/audit/fixture),
`landing` and brand evidence under `lf-evidence/brand-light/`, desktop logs under `/tmp/desk-*.log`
(re-run at integration).

**Independent review (`slice1-reviewer`, task-4): ACCEPT WITH FOLLOW-UPS.** No code, gate, security
or commit-readiness defect was found; the reviewer independently re-ran every gate on `7e5bb167`
(including its own real-device `gate:local` leg) and confirmed M1–M5 fixed in code and F1/F6/F7/F8
fixed. The one Medium finding was docs-only (stale "uncommitted/working tree" wording and the
PRODUCT rule-8 skip-link sentence); a docs-only follow-up corrects it. Report:
`/mnt/build/lanes24/slice1-review-final.md`; evidence:
`/mnt/build/lanes24/lf-evidence/slice1-review-final/`.

**Known slice-1 follow-ups (non-blocking; do not claim them done):**

- The local page palette (`device/console-page/web/src/local/local.css`) is still exempted in
  `device/console-page/web/src/layoutContract.test.ts`; `device/ui` + `summrise-console-page`'s token
  contract has **not** yet been extended to the local palette. The a11y audit measured the real drawn
  pairs (0 contrast failures in 18 states), so this is contract coverage, not a known contrast miss.
- `lf-evidence/slice1-final/audit/audit.mjs` still carries the old global "exactly one
  `aria-current`" heuristic; a follow-up a11y audit should count one current per navigation group.
  Page follow-ups F3 (760 px machine-selector truncation) and F4 (`document.title` vs h1 wording)
  from `lf-evidence/a11y-visual/REPORT.md` were not in the slice-1 item list and are untouched.
- Real Windows interactive desktop behavior (titlebar drag, tray clicks) is not tested here; it is
  part of 2.2.0 canary acceptance on 9VH/84T.
- `icon.ico` stays at 7 sizes; 20/40 px parity with the installer was skipped for slice 1.
- The activity crop on the landing page is still the retained pre-local-first redacted render.
- The two 2.1.0 finalize Python suites that read the removed `.superpowers/` evidence still fail
  (non-CI): `scripts/test-build-finalize-config.py` (10/12) and `scripts/test-finalize-release.py`
  (1 error). The 2.2.0 release-tooling slice rewrites or deletes them; `cargo test -p summrise-release`,
  `test-release-role-contract.py` and `test-verify-release.py` pass.

### 2.2 Slice 2 — group backend (preserved on `wip/lf-snapshot-20261217`, NOT in the slice-1 tree)

The pre-isolation tree is preserved as commit `4582a3bc` on branch
`wip/lf-snapshot-20261217` (`git show wip/lf-snapshot-20261217`; parent `4e44ad5e`). It contains the
slice-1 work **before** the page/brand/checks fixes plus the paused group WIP and the docs cleanup.
The clean slice-1 tree was produced by reverting the group-only files and the group hunks in the
shared files; nothing was lost.

Group-only files in that snapshot: `device/device/src/group/{mod,proto,store,adapter,hook,host,tests}.rs`,
`device/device/src/mesh/tests/group.rs`, `device/device/src/http/group.rs`,
`device/device/src/http/group_client.rs`; modified shared files: `device/device/src/mesh.rs`,
`device/device/src/http.rs`, `http/{app_state,router,loopback,serve}.rs`, `device/device/src/hub.rs`,
`device/device/src/main.rs`, `device/device/src/entry/{mod,door,door/tests,test_support}.rs`,
`device/device/src/mesh/tests.rs`, `device/device/src/mesh/tests/events.rs`. To resume: create the
group branch/worktree from the slice-1 tip and restore those files/hunks from the snapshot (the
slice-1 edits to `Cargo.toml`, `tests/local_mcp.rs` and `tests/local_entry_scope.rs` stay).

- **Not compiling at pause:** `http/group.rs` imports `crate::mcp::MAX_BODY_BYTES` (test-only
  re-export); `http/group.rs:1800` moved `host`; `AppState` test initializers missing `group_dial`;
  `http/group_client.rs` tests pass `&TempDir` as `&Path`; group-core/group-device test compile errors
  were still being fixed. No group suite is green; re-run `cargo check --tests` first after restoring.
- **group-mcp hook is absent:** `entry/mcp/group.rs` does not exist; `http/serve.rs` calls
  `GroupHost::open(..., None)` so the `mcp` op answers `mcp_unavailable`. No remote page MCP is
  proven end to end.
- **Must-fix review findings (details in `/mnt/build/lanes24/lf-group-mcp-review.md`; the status
  doc's own §2.2 list from the pause remains the checklist — the older `lf-group-review.md` path
  referenced at the pause is not present on disk, so this section is the durable record):**
  - **Replayable auto-learn (HIGH):** `mesh.rs` learns `host_peer_id` from any admitted control-only
    fact sender; `ControlStateV1` does not bind the hub peer id, every registered device receives the
    same fact, and control admission has no nonce/replay check. For 2.2.0 **disable auto-learn**;
    seed `group-client.json` with the explicit host peer id during upgrade, or let the operator enter
    the group address. Never re-enable without binding `peer == fact.hub_peer_id` + workspace check.
  - `/mcp/all` gateway sends `{fleet_token, request, page:false}` with **no `device`**, while the
    host's `op_mcp` requires `params.device` before the hook → every real gateway call fails
    `400 invalid_request`; `device` must be optional for `page:false` (target resolved by the
    aggregate), required for `page:true`, plus a real-host test.
  - Admin audit rows carry only `actor: "admin"` (no acting admin device id); `group.mcp`/`denied`
    rows need caller/target/actor attribution; `McpAuditRow`/`McpCallAudit` currently hardcode
    `actor: None` (adapter plumbing).
  - Page remote MCP must use the host-minted 60 s one-shot grant bearer through loopback
    `/mcp/:device` (not a 1-hour token-store token or a `Caller::Client` audit); `GroupMcpCall` must
    not `Debug`-print the fleet token.
  - 1 MiB mesh frame limit: an oversize body currently maps to `503 host_unreachable`; it must be a
    `413 payload_too_large`. `runs.*` budgets (120 s client vs 30 s host→target) need a deliberate
    v1 limit. Gateway error bodies should preserve host status/Retry-After semantics.
  - `group.rs` and `group-client.json` have multiple writers (`mesh::remember_host_peer_id` vs
    `save_client_config`/clear) with no serialization; remove auto-learn, then keep one writer.
  - Last-admin / `hub_peer_id` admin invariant is guarded by id checks but `validate_doc` does not
    assert `roles[hub_peer_id] == Admin`.
  - Boot ordering: mesh serves before `GroupHost::open`; a booting host can briefly answer
    `group_disabled` — treat as retryable or open before serving.
- **Page/group integration mismatches found by inspection (must align before page group testing):**
  - join body `{host, code}` in the page vs `{host_peer_id, code}` in the contract; the page label
    "Host private address" with placeholder `100.85.163.159:8443` is wrong — the address is the
    64-hex group address (host peer id) shown in the host panel;
  - host-down status shape mismatch: contract 200 `{joined:true, reachable:false}` vs the page
    parsing any `joined:true` as joined; pick one (503 `host_unreachable` or page maps cached
    `reachable:false`);
  - member admin-pairing entry is unreachable (`LocalGroup.tsx:643` disables the only entry when not
    admin); host offline with the page open is not detected (no periodic status refresh; only
    Retry); acceptance LOC-3 wording conflict;
  - device-gate `closedRoutes` still expects local `/mcp/all` → 404 (now 405/503);
  - retired-entry real-process tests (`mcp_hub.rs`, `journal_fanout.rs`, `terminal_stream_entry.rs`,
    `m5_drill.rs`, `login_link.rs`, …) sign in through the removed hub entry; `EntryMode::GroupHost`
    makes them fail. Adapt them to the local/group doors or retire their sign-in legs explicitly —
    do not weaken what still holds.
- **Host package research (`/mnt/build/lanes24/group-research/03-host-package.md`):** vm2 migrates
  via `deploy-hub.sh --deploy` (not `install-hub`); role.json `allowed_hosts`/`entry.bind` move to
  `127.0.0.1`; keep 84T's `work.saisi.online` bridge untouched; a fresh no-mesh device cannot dial
  the host until mesh facts are present — canary covers only existing 9VH/84T identities.
- **Test gaps in the WIP:** all group tests use mocked transports; a real two-process broker/relay
  e2e and a real group-host/page e2e (joined admin/member, page remote MCP, gateway `/mcp/all`,
  host-down cached+Retry) are required before slice 2 is accepted.

### 2.3 Commit, push and deploy state

- Slice 1 is committed on `main` as `d86a90e8` on top of `4e44ad5e` (541 files: page, local MCP,
  desktop, brand/landing, static gates/CI, docs and the obsolete-record cleanup). A follow-up docs
  commit records the landing deployment; the WIP snapshot branch stays unmerged.
- Push: the commit is pushed to `origin/main` (`https://github.com/SilasVale/summrise.git`) together
  with the docs follow-up (see `git log origin/main..main` — empty after the push); the old
  `4e44ad5e` design commit is included in that push.
- **Landing: deployed and verified live.** Worker version `0d46451d-0a99-495a-8b00-f35bb20de6c4`
  (previous `c88104a1…`) serves `https://summrise.saisi.online`: live index `sha256 c783accc…`
  byte-identical to `landing/public/index.html`, references `favicon.f14f542bed.svg` and
  `og.3d3c9fb2a7.png`, live asset hashes match the tree, old `favicon.ecac70f931.svg` /
  `og.66f45358aa.png` return 404, 0 console references
  (`/mnt/build/lanes24/lf-evidence/landing-redeploy-light.txt` and
  `landing-redeploy-light-verify.txt`). The 2.2.0 canary release itself is still pending; the
  landing copy describes the local-first product ahead of the published release.
- **2.2.0 canary:** not released, not deployed; vm2 is still on its previous state and 9VH/84T are
  untouched. `2.1.0` stays held/obsolete.

## 3. Next steps (in order)

1. **Slice 2 group backend:** restore the group WIP from `wip/lf-snapshot-20261217` onto the slice-1
   tip, fix the compile errors, resolve every must-fix in §2.2, wire the group MCP hook and the
   60 s grant path, disable auto-learn and seed explicit host addresses, make the group suites green,
   add real two-process broker/relay and page group e2e, run the independent security/audit review,
   then commit.
2. **2.2.0 canary release/acceptance:** migrate vm2 to the group host (`deploy-hub.sh --deploy`,
   loopback-only, no nginx change), upgrade 9VH and 84T as existing identities, execute the
   acceptance checklist incl. Windows interactive checks, keep `2.1.0` held, and only then plan
   console teardown (`:443` default-deny guard first).
3. **Release tooling:** rewrite or delete the 2.1.0 finalize/stage/mirror scripts and the two failing
   Python finalize suites; produce the 2.2.0 candidate bundle, upgrade evidence and ledger; update
   `docs/RELEASE.md`.
4. **Slice-1 follow-ups when convenient:** extend `device/ui` + `tokens.rs` to the local palette and
   drop the `layoutContract.test.ts` exemption; add a per-nav-group a11y audit; recapture the
   activity crop; decide icon 20/40 parity.
5. **Docs stay current:** update this file and `docs/README.md` when work lands; historical records
   get a banner, not a silent rewrite.

## 4. Where the work and evidence live

All under `/mnt/build/lanes24/` (outside the repo; same host survives a new session):

- slice-1 reports: `slice1-page-finisher.md`, `slice1-brand-landing.md`, `slice1-checks-wiring.md`;
  final evidence: `lf-evidence/slice1-final/` (typecheck/test/build/gate/audit/fixture/real-gate),
  `lf-evidence/brand-light/`, `lf-evidence/local-gate/`.
- earlier reviews/evidence: `lf-review-slice1.md`, `lf-group-mcp-review.md`,
  `lf-evidence/a11y-visual/REPORT.md`, `lf-evidence/gates/`, `lf-evidence/review/`,
  `lf-evidence/fixture/`.
- logs: `slice1-workspace-tests1.log`, `slice1-clippy1.log`, `slice1-release-tests.log`,
  `slice1-xwin-check2.log`, `slice1-real-gate4.log`, `slice1-gate-local-final.log`,
  `slice1-buildweb-check2.log`, `slice1-brand-verify.log`, `slice1-review-final.md`.
- group WIP: `wip/lf-snapshot-20261217` in the repo; reports `group-core-impl.md`,
  `group-mesh-impl.md`, `group-device-impl.md`, `group-research/01..06`,
  `group-research/03-host-package.md`, `lf-group-contract.md` (v2 mesh RPC), `lf-windows-upgrade.md`,
  `lf-release-plan.md`, `lf-draft-obsolete.md`; the old `lf-group-review.md` is not on disk (see §2.2).
- landing: `lf-evidence/landing-redeploy.txt` (previous deploy `c88104a1…`),
  `lf-evidence/landing-redeploy-light.txt` + `landing-redeploy-light-verify.txt` (current
  `0d46451d…`); old OG draft `/tmp/og-draft2.png` is superseded by
  `landing/public/assets/og.3d3c9fb2a7.png`.
- environment: `root-helper.sh` (root commands on vm2), `CARGO_BUILD_JOBS=2` + separate
  `CARGO_TARGET_DIR` for concurrent cargo runs; `cargo xwin` needs `WINDRES=/usr/bin/llvm-windres`
  on this host; never print tokens/seeds; never `chmod /dev/null`.
- WIP snapshot: `git show wip/lf-snapshot-20261217` = `4582a3bc` (pre-isolation tree; parent
  `4e44ad5e`).

## 5. Documentation and obsolete-artifact cleanup (2026-12-17, done ~20:35 CST)

The operator approved deleting obsolete history rather than keeping banners, to stop old docs
polluting AI. Git history retains everything.

**Removed from the working tree (git history only):** 140 `docs/superpowers/` files (old loop
specs/plans/reviews/archive), 20 dated `docs/design/` records and their old diagrams/evidence, 23
`docs/release-notes-*.md`, `docs/ENVIRONMENT.md`, `docs/RELEASE-FINALIZE.md`,
`console-runs-t9-report.md`, `round18/`, `.superpowers/`, `docs/verification/`, `docs/ux-quality-bar.md`,
the old M6 `deploy/` docs, READMEs and runbooks (the three config templates under `deploy/hub/` and
`deploy/nginx/` were kept because legacy `scripts/deploy/install-hub.sh` and
`test-shell-tools.sh` read them); the empty `.gitignore.add`; 18 obsolete page gate/tool scripts under
`device/console-page/web/scripts/`; the retired landing capture/gate tools and old `landing/shots/`;
retired hub-entry scripts (`hub-entry-fixture.sh`, `mirror-proof-entry.sh`, `smoke-entry-door.sh`,
`smoke-enroll-hub.sh`, `refresh-console-dist.sh`, `gate-ledger.sh`, `gate-certify.*`); the dead
desktop `device-page.js`; old hub-entry CI steps (`gate:device`, the hub-entry product loop/mirror
proof/enrolment smoke, `gate:browser`/`gate:flow`/`gate:motion`); old one-off tools
(`scripts/perf-gate.mjs` + test, `author-paint-scope.mjs`, `measure-forward-cap.py`,
`measure-forward-concurrency.py`); 12 old ignored installer build EXEs under `device/installer/`
(982 MB), untracked leftovers in `round18/`/`.superpowers/`, `landing/.wrangler` cache, and old one-off
gate-tool references cleaned from `scripts/check.sh`/`scripts/pre-push-gates.sh` and comments.
`gate-local.mjs` no longer imports the removed `journey-harness.mjs`: `findChromium` is inlined.

**Current truth after cleanup:** `AGENTS.md`, `docs/README.md`, `docs/PRODUCT.md`, this file,
`docs/design/2026-12-17-*` (architecture, acceptance, status), `docs/OPERATIONS.md`,
`docs/QUICKSTART.md`, `docs/CONNECT-MCP.md`, `docs/ARCHITECTURE.md`, `docs/mcp-endpoint.md`,
`docs/RELEASE.md`, `docs/PLUGINS.md`, `docs/PROTOCOL-REFERENCE.md`, `docs/MAINTENANCE.md`,
`docs/operations/*`, `docs/contracts/*`, `device/README.md`,
`device/desktop-electron/README.md`, `landing/README.md`. The three live contract fixtures now live in `docs/contracts/`: `audit-buckets.json` and
`layout-contract.json` moved from `docs/superpowers/specs/`, and `c6-contract-fixture.json` moved
from `.superpowers/sdd/round36-release/`; `node scripts/check-c6-contract.mjs` passes (25 rules,
16 cases) and the page layout/audit contract tests pass on the moved files.

**Still to remove when slice 2 lands (old entry/page mode; cannot delete safely before the group
host replaces it):**
- Runtime old hub-entry: `entry/auth*`, `browser*`, `sessions`, `identity`, `mount`, `routes`,
  `reads`, `stream`, `terminal`, `upstream`, the old `OperatorPage` mode/route matrix, hub-event
  feed routes, old `entry/mcp` page-bridge/principal-gate/aggregate paths, and the retired routes
  `/next`, `/auth`, `/logout`, `/fleet*`, `/tokens*`, `/tools`, `/workspace*`, `/principal/assertion`,
  `/audit*`, `/entry/identity`, `/grants*`, `/members*`, `/enroll*`, `/mesh` on the entry.
- Old page: `App.tsx`'s hub-mode shell and the old five-surface components/tests that only old
  entry mode or old tests import (identify by import graph when `OperatorPage` is deleted); legacy
  `#signin`/hub hash handling; old hub fixture expectations.
- Old-entry integration tests: `device/device/tests/{login_link,mcp_hub,journal_fanout,
  terminal_stream_entry,m5_drill,receipt_cli,swap_ingest,forward_wire}.rs` and the old
  entry/mount/routes/hub tests — adapt to local/group doors or retire explicitly.
- Desktop names: `hub-entry.js` and `console-links.ts` keep current local-entry/deep-link
  logic but carry stale names. (The host/offline light mark is done; tests pin it.)
- Release/M6 tooling still pinned to 2.1.0/console: `scripts/finalize-release.py`,
  `build-finalize-config.py`, `stage-release-bundle.py`, `device/release/**`,
  `scripts/{release-canary,canary-watch,publish-canary.bash}`,
  `.github/workflows/installer.yml` mirror origin, and the `scripts/deploy/` console/M6 helpers
  (`console-retire.ps1`, `backup/restore-console-host.ps1`, `hub-nginx-switch.sh`,
  `hub-acceptance.sh`, `hub-token-proof.py`, `exposure-audit.sh`, `c5b-m4m5-drill.sh`, …). Decide
  what 2.2.0 canary reuses before deleting; the console teardown is post-canary.
- Old tests for the retired entry also pin `SUMMRISE_CONSOLE_GRANT_KEY` as a fixture root; keep the
  public test pin until the group test root replaces it, never a production secret.
- Release tests that read the removed `.superpowers/` evidence now fail and must be rewritten or
  deleted with the release-tooling slice: `scripts/test-build-finalize-config.py` (10/12 fail because
  `finalize-release.py` pins a trusted helper under `.superpowers/...`), plus the finalize fixtures in
  `device/release/tests/` and `scripts/test-finalize-release.py`; the helper copy at
  `scripts/stage-release-bundle.py` still matches the pinned sha256 `49479614…`. (Note:
  `cargo test -p summrise-release` passes today, so these are Python-side/evidence-fixture failures.)
