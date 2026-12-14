# C5c execution plan — page & identity leave the console (2026-12-14)

Status: executable slice plan for C5c, the third slice of
`2026-12-13-console-binary-retirement-design.md` §2 (lines 86–94). Baseline
tree: main `04d50d1f` (branch `docs/c5c-plan-1214`). Every `file:line` below
was grep-measured on that tree; §7 lists where the 2026-12-13 spec (baseline
`468366ce`) and the C5d/C5e inventory (`/mnt/build/c5de-inventory.md`,
baseline `7e67610f`) have drifted. This document changes no code.

Scope is exactly C5c: inventory rows **B-glue** and **C** of the retirement
spec §1. Rows A, D, E-store, F, G, H, I, J, K, L belong to C5a, C5b, C5d and
C5e and are named here only where C5c must not break them or must wait for
them. Two inventory items overlap this lane but stay out of C5c scope: the
token contract test (inventory §6 item 2, `device/console/tests/tokens.rs`)
and `console-page::route_paths` ownership (inventory §6 item 3); C5c touches
them only where a route deletion forces a row edit (§5, step C5c-5).

## 1. Measured inventory on current main

### 1.1 Row B-glue — page hosting glue in the console

The page role itself is the surviving `summrise-console-page` crate
(`device/console-page/src/lib.rs:25` re-exports `route_paths`, `router`,
`Page`); what the console owns is the seam around it.

| # | Responsibility | Fresh anchor (main `04d50d1f`) | C5c disposition |
|---|---|---|---|
| B1 | Build + stamp the served page (version, ops mode) | `device/console/src/http/page_host.rs:84` `build_page`; called at `device/console/src/http/console.rs:104` | Delete with `page_host.rs`; the entry door already builds its own `StaticPage` (`device/device/src/entry/mod.rs:230`) |
| B2 | Page-directory override + signed-manifest trust (fail-closed) | `page_host.rs:93` (`SUMMRISE_CONSOLE_PAGE_DIR`), `page_host.rs:129` `page_trust`; entry equivalent `device/device/src/entry/mod.rs:220` | Delete console form; entry form is the survivor. Env-var parity is a step-3 check (§6) |
| B3 | `PageSource` reads over console state (follow/newest/running/events_after) | `page_host.rs:27` `PageReads`, impl `page_host.rs:35` | Delete; entry serves `/events` from its own feeds (`device/device/src/entry/door.rs:287`) |
| B4 | Operator gate over the page role's `/events` | `page_host.rs:159` `operator_gate`; installed at `console.rs:456` | Delete; entry's `/events` is assertion-gated at the door (`door.rs:287`, handler in `device/device/src/entry/events.rs`) |
| B5 | Mount page router beside control router | `console.rs:451` merge of `summrise_console_page::router(page)` | Delete console mount; entry mounts `static_router` itself (`door.rs:205`) |
| B6 | Page bytes live inside the crate-to-be-deleted | `device/console-page/src/stamp.rs:9` (`../../console/web/dist/index.html`), icons `device/console-page/src/static_page.rs:20` | **Not C5c's move** — Cut4a (§3). C5c must not delete `device/console/web` |

### 1.2 Row C — operator session, login link, browser identity

| # | Responsibility | Fresh anchor | C5c disposition |
|---|---|---|---|
| C1 | Session store on disk (`sessions.json`, hashes only) | `device/console/src/auth.rs:33` `Session`; path `auth.rs:353`; load `auth.rs:390`, `auth.rs:434`; save `auth.rs:450`; lifetime `auth.rs:28`; startup load `console.rs:123`; state field `device/console/src/http/state.rs:43`; cap `device/console/src/http.rs:244` | Delete store + field + startup load. No successor: entry store is `entry-sessions.json` (`device/device/src/entry/sessions.rs:27`) |
| C2 | `POST /auth` (operator token or login code → session + cookie) | Route `console.rs:243`; handler `device/console/src/http/session.rs:249`; credential check `session.rs:152` | Delete handler + route. Entry twin exists: `device/device/src/entry/auth.rs:561`, mounted at `auth.rs:825` |
| C3 | `GET /session` probe | Route `console.rs:249`; handler `session.rs:41` | Delete. Entry twin `auth.rs:658` answers the same page probe |
| C4 | `POST /logout` | Route `console.rs:250`; handler `session.rs:106`; persist-before-adopt `session.rs:83` | Delete. Entry twin `auth.rs:752` (revoke rides the refresh upstream call) |
| C5 | `GET /next` login-link redemption + `--login-link` CLI + code file | Handler `device/console/src/http/login_link.rs:24`; route `console.rs:248`; CLI `device/console/src/main.rs:96`; code mint/write `main.rs:106`, spend `session.rs:159`, `login_link.rs:45`; store `device/console/src/store.rs:74`, `store.rs:105`, `store.rs:167` | Delete all console forms. Entry `/next` exists (`auth.rs:789`) but its code still spends through the console exchange — custody moves in step C5c-2 |
| C6 | Identity resolution behind every operator route (Access JWT, trusted proxy, entry principal, session cookie/bearer) | `device/console/src/http/identity.rs:42` `identity_from`; session leg `identity.rs:92`, `identity.rs:115`; proxy leg `device/console/src/http/proxy.rs:16`; extractor `device/console/src/http/operator.rs:54`, impl `operator.rs:61` | Delete the session/cookie legs with C1. Access/proxy legs: see the step-4 decision gate (§5) — they are wider than spec row C (drift D6) |
| C7 | Cookie + CSRF helpers for the session (`summrise_session`, login-CSRF refusals) | `device/console/src/http/session.rs:296` `SESSION_COOKIE`, lookup `session.rs:298`; `device/console/src/http/forwarded/cookie.rs:57`, `forwarded/cookie.rs:71`; refusals `forwarded/csrf.rs:88`, `forwarded/csrf.rs:104` | Delete session-cookie helpers; keep any helper a surviving route still calls (audit in step C5c-5). Entry has its own origin checks (`device/device/src/entry/auth.rs:235`) |
| C8 | Entry exchange reuses console `/auth` + `/logout` via oneshot, mints assertion from the fresh session | Contract doc `device/console/src/entry.rs:7`; exchange `device/console/src/entry/bootstrap.rs:21`, oneshot `/auth` at `bootstrap.rs:38`; refresh `bootstrap.rs:59`; mint `bootstrap.rs:134` over `device/console/src/assertion.rs:312` `mint_configured`; rotation `bootstrap.rs:196` | Delete the bootstrap ops once step C5c-1 gives the entry a non-console mint. This row is why C5c waits on C5b (§3) |
| C9 | Access auto-sign-in layer (Access JWT on `/next` mints a session silently) | `device/console/src/http/proxy.rs:89` `access_sign_in`, session mint `proxy.rs:124`; layered at `console.rs:461` | Delete with C2/C6 unless the §5 step-4 gate rules otherwise. Tests `device/console/tests/console/web_access.rs:142`, `:222`, `:242` pin its behavior |
| C10 | Page client calls `/auth` `/session` `/logout` same-origin | `device/console/web/src/api.ts:855`, sign-in `api.ts:857`, logout `api.ts:867`; comment `device/console/web/src/App.tsx:1365` | No client change needed: entry mounts identical paths (`auth.rs:827`). Entry-origin detection already shipped (`device/console/web/src/entryIdentity.ts:309`) |

Non-browser session consumers that C5c deletion would break — these are
C5b/C5d scope, and they gate step C5c-5, not step C5c-1:

- Member join-code sign-in: `device/console/src/http/workspace/members.rs:180`
  mints a session via `new_session` (`session.rs:206`).
- C1 mint caller dual-read: `device/console/src/http/operator.rs:214`
  (`session_from` fallback beside permanent tokens).
- Peer/workspace session leg: `device/console/src/http/workspace/peer.rs:84`.

### 1.3 What already lives at the device entry (C2/C3 landed in-tree)

- Page serving: `device/device/src/entry/mod.rs:230` builds `StaticPage`
  with page-dir + manifest trust (`mod.rs:220`); public router mounts it at
  `device/device/src/entry/door.rs:205`. The panel also consumes the page
  crate (`device/device/src/http/router.rs:385`).
- Browser identity: `auth_router` mounts `/auth` `/next` `/logout` `/session`
  (`device/device/src/entry/auth.rs:825`); assertion verified offline at
  `auth.rs:343`; refresh rotation with grace window in
  `device/device/src/entry/sessions.rs:49`.
- The missing link is minting custody: without `control_plane` config the
  door serves the page but nobody can sign in (`mod.rs:235`; `None` case
  `mod.rs:68`). With it, exchange/refresh ride `LinkedControlPlane`
  (`device/device/src/console_entry/link.rs:219`) to the console channel,
  where C8 happens. **C5c is precisely the removal of that last console
  dependency from browser sign-in.**

## 2. Dependencies and assumptions

| Dependency | State on main `04d50d1f` (measured) | Consequence for C5c |
|---|---|---|
| C2 page decoupling | **Landed in-tree** for serving (§1.3); page *source tree* not moved (B6) | Step C5c-3 is a cutover of record, not new serving code |
| C5b control-plane minting (spec §2 C5b, lines 73–84) | **Not landed.** Console still mints: `bootstrap.rs:134`, `assertion.rs:312`; operator token verified only in console (`session.rs:152` over `device/console/src/config/secrets.rs:144`); routes `/tokens` `console.rs:287`, `/grants` `console.rs:284`, mint push `console.rs:412` all present | C5c-1 cannot start until the device control role can mint assertion+refresh under B1 custody. The B1 *ruling* is done and partially implemented as config (root at operator holder, revocable epoch subkey: console flags `device/console/src/config/flags.rs:10`; entry pin `device/device/src/entry/subkey.rs:19`, `:53`) — ruling done ≠ minting moved. Do not re-centralize on a temporary device (spec §4) |
| C5a data plane (routes F/G/I) | **Not landed.** Cutover staged but default off: `device/console/src/cutover.rs:31` `ROUTE_ISSUER_AVAILABLE = false`; console `/mcp` still mounted `console.rs:335` | C5c's gate (sign-in → page → call, no console) uses the entry browser door (`device/device/src/entry/browser.rs:1` doc contract), which exists in-tree. Non-browser console-relay calls are C5a's problem and must not block C5c-1..4; the final no-console fixture (§6) needs the C3 mesh call path only |
| Cut4a page-tree move (inventory §2.6/§6.1) | **Unknown to this lane; assumed NOT landed** — evidence: `stamp.rs:9` and `static_page.rs:20` still include bytes from `device/console/...` | Assumption stated explicitly: **Cut4a lands before C5c-5** (console crate deletion is C5d, but C5c-5 deletes `page_host.rs` and stops the console serving the page; the page tree itself moves only in Cut4a). If Cut4a slips, C5c-5 deletes glue only and leaves `device/console/web` exactly as-is for Cut4a/C5d — never delete the page tree in C5c |
| C4 entry/control role | Landed in-tree (§1.3) | Entry auth surface is the target shape; no new routes invented |

Unblocks: **C5d** (crate deletion) requires C5c-5 done — after C5c, the
console holds no page and no browser identity, leaving only routes
A/D/E-store/F/G/H/I/J/K/L duties for C5a/C5b/C5d. C5e then removes the
deployment surface.

## 3. Invariants (retirement spec §3, carried through every step)

One authorization + one audit pair per call at the target; bearer / grant /
assertion wire shapes unchanged; offline verification against pinned roots;
signed releases only; workspace isolation in refusals. Rollback for every
step is redeploy of the previous signed release (spec §2 rule); hash-only
stores (`sessions.json` included) are readable by the prior release, so no
step needs migration code. Within C5c's commit series the old console path
may survive intermediate commits, but **no step ends with it retained**:
each numbered step below is one mergeable commit (or commit series) whose
tree no longer offers the deleted form.

## 4. Ordered steps

### C5c-0 — Dependency gate + no-console fixture skeleton (no behavior change)

- Confirm C5b device-control minting is in main (assertion + refresh minted
  without a console process; epoch-bump revocation green). If absent: STOP,
  report blocked-on-C5b. Do not start deletion steps.
- Land the acceptance fixture as a *failing-then-documented* test target in
  `summrise-device` entry tests: start device A's entry door only (no
  console process, no console link configured), sign in at `POST /auth`,
  read `GET /session`, open the page skeleton, assert no `sessions.json`
  appears in any data dir. Today this fails at sign-in (upstream call has
  nowhere to go, `mod.rs:235`) — that red is the step's deliverable proof.
- Rollback: revert the test-only commit; nothing runtime changed.

### C5c-1 — Exchange minting leaves the console bootstrap (C8 dies)

- Repoint the entry's `ControlPlane` exchange/refresh
  (`device/device/src/entry/upstream.rs:84`, `:113`) from the console
  channel (`link.rs:219`) to the device control role's local mint under B1
  custody (operator root holder + epoch subkey; subkey pin already at
  `subkey.rs:53`). Typed-token and login-code credentials keep today's
  shapes (`upstream.rs:91` body: `holder` + one of `token`/`code`).
- Delete console `entry/bootstrap.rs` exchange/refresh ops (`:21`, `:59`)
  and their oneshot reuse of `/auth` (`:38`); `http_dispatch` (C5a/C4 scope)
  is untouched. Console `/auth` still exists for direct console-origin
  sign-in until C5c-5 (intermediate commit only).
- Session facts the mint needs (role/principal) now come from the control
  role's workspace/member state, replacing `identity_for_refresh`
  (`bootstrap.rs:121`) and the console-session-as-refresh-token design
  (`entry.rs:20` doc). Member assertions must never mint as owner — pin
  with the existing behavior test name from `bootstrap.rs:297`, moved to the
  device-side suite.
- Rollback: redeploy previous signed release; entry refresh cookies issued
  by the new mint verify offline against the same pinned root/subkey, so a
  rollback does not strand signed-in browsers mid-assertion-life.

### C5c-2 — Login-code custody moves to the device (C5)

- The device control role mints and spends one-time login codes (same file
  contract as `store.rs:74` today, new home under the device data dir);
  `--login-link` becomes a device CLI act (today `main.rs:96`). Entry
  `/next` (`auth.rs:789`) already redeems codes via exchange — after C5c-1
  it spends device-side with no console in the path.
- Delete console spend sites: `login_link.rs:45`, `session.rs:159`; delete
  `write_login_code`/`spend_login_code` console store (`store.rs:105`,
  `store.rs:167`) once no console caller remains. Login-CSRF refusal parity:
  console refuses cross-site before spending (`login_link.rs:35`,
  `forwarded/csrf.rs:104`); entry refuses via `check_sign_in`
  (`auth.rs:235`) — add a parity test (cross-site `/next` must not burn the
  code) before deleting the console form.
- Rollback: redeploy previous release (console reads its old `login.code`
  file; device-issued codes in flight expire in two minutes and are simply
  re-minted — state this to the operator, do not migrate codes).

### C5c-3 — Page origin of record becomes the device entry (B1–B5 superseded)

- Deployment default flips: operators open the page at a device entry
  origin. Entry already serves page + identity + auth (§1.3); this step
  makes entry-origin the tested, documented path (OPERATIONS page-identity
  rows only — full console-section rewrite is C5e).
- Equivalence checklist before any console glue is touched: stamp version
  (entry `StaticPage::new(&release.version, "")` at `mod.rs:230` — ops-mode
  stamp rides console's `build_page` today, `page_host.rs:84`; confirm the
  page does not need the console ops stamp when served from entry, or carry
  it), page-dir override + manifest fail-closed parity (B2 vs `mod.rs:220`),
  `/events` gating parity (B4 vs entry assertion gate at `door.rs:287`).
- Console still builds/serves its page in this step (rollback face), but no
  test or fixture may use console origin as the sign-in proof anymore.
- Rollback: redeploy previous release; bookmarks to console origin keep
  working on the rolled-back release.

### C5c-4 — Browser identity is the entry assertion exchange only (C6/C9 decision)

Decision gate (Lead must answer before this step starts; default below):

> Cloudflare Access and trusted-proxy auto-sign-in (`access_sign_in`
> `proxy.rs:89`, proxy leg `proxy.rs:16`, Access leg in `identity.rs:54`)
> today mint console sessions silently. At the entry there is no Access
> verify in-tree. **Default ruling for this plan: Access-fronted browser
> sign-in retires with the console session.** Operators sign in at the
> entry by typed operator token or login code (C2/C5 shapes, unchanged).
> If operations require Access at the entry, STOP: that is new entry
> identity work (JWT verify at the door), sized and scheduled separately —
> do not smuggle it into C5c.

- With the ruling recorded: delete `access_sign_in` layer (`console.rs:461`
  wiring, `proxy.rs:89` body) and the Access/proxy session-minting legs;
  `identity_from` session leg (`identity.rs:92`) dies with C1 in C5c-5, not
  here, because non-browser console routes still authenticate through it
  until C5b/C5d remove them. This step removes only the *browser sign-in*
  behaviors: silent Access minting on page load, and the `access_logout`
  edge-logout answer (`session.rs:128`) — entry `/logout` already answers
  `access_logout: null` (`auth.rs:780`); page must stop depending on the
  edge URL (check `api.ts:867` caller; `forgetPrincipal` already runs).
- Rollback: redeploy previous release (Access deployments regain silent
  sign-in; no data migration).

### C5c-5 — Deletion commit: console session + page glue gone (B, C1–C7, C9)

Gate first: C5b must have moved mint/join session issuance off
`new_session` (§1.2 non-browser consumers) or this step waits. Then, in one
commit series:

1. Remove routes `/auth` `console.rs:243`, `/next` `console.rs:248`,
   `/session` `console.rs:249`, `/logout` `console.rs:250` from
   `control_route_table` (`console.rs:238`).
2. Delete `http/session.rs` (whole file: probe `:41`, logout `:106`,
   authenticate `:249`, cookie lookup `:298`), `http/login_link.rs`
   (whole file), session legs of `http/identity.rs` (`:92`, `:115`) and
   `page_host.rs` (whole file: `build_page` `:84`, `operator_gate` `:159`);
   remove the page merge + gate layer (`console.rs:451`, `console.rs:456`)
   and the `access_sign_in` layer (`console.rs:461`, if C5c-4 kept it).
3. Delete the session store: `auth.rs` session types/load/save
   (`auth.rs:33`, `:353`, `:390`, `:434`, `:450`), `Inner.sessions`
   (`state.rs:43`), startup load (`console.rs:123`), cap (`http.rs:244`).
   Audit surviving users of `auth.rs` helpers (`random_32` `auth.rs:58`,
   `constant_time_eq` `auth.rs:71`, `bearer_secret` `auth.rs:65`) before
   deleting anything shared — move, don't duplicate.
4. Delete forwarded session-cookie/CSRF helpers with no surviving caller
   (`forwarded/cookie.rs:57`, `:71`; `forwarded/csrf.rs:88`, `:104`).
5. Update `docs/CONSOLE-ROUTES.md` rows for the four routes (`:58`–`:61`)
   and the auth vocabulary rows (`:25`, `:33`, `:34`) in the same commit;
   `routes_doc` test updated same commit. (Doc + test *deletion* is C5d —
   spec §1 rule: never the doc alone, and never early.)
6. Move/delete tests: console `auth_session.rs` cases (`:22`, `:48`, `:65`,
   `:79`, `:97`, `:135`) and `web_access.rs` sign-in cases (`:142`, `:167`,
   `:222`, `:242`, `:285`, `:329`, `:348`, `:554`) die here; their entry-side
   equivalents must already exist and pass (pins in
   `device/device/src/entry/auth/tests.rs`: `:224` exchange
   sets two cookies, `:269` bad credential 401, `:401` rotation, `:514`
   logout revocation, `:638` cross-site sign-in refusal). Any console-only
   behavior with no entry equivalent is a STOP, not a silent drop (§6).

Rollback: redeploy previous signed release (it re-creates `sessions.json`
on first sign-in; the orphaned file from the deleted form is hash-only and
harmless). In-tree: `git revert` of this step restores the deleted modules
whole — they are file-separable by design.

### C5c-6 — Proof hardening: no-console fixture + browser gate at a device origin

- The C5c-0 fixture goes green end-to-end with no console process and no
  console link: sign-in → page → one mesh call → target writes exactly one
  authorization + audit begin/end pair (spec §3 invariant).
- `gate:browser` gains a device-origin leg (today it stubs console routes
  in Playwright — drift D7, §7): real entry door origin, real `/auth`
  exchange, marker readback. The stub leg stays for page-shape coverage
  until C5d; the device leg is the C5c acceptance proof.
- Docs: OPERATIONS/ARCHITECTURE page+identity rows updated to entry-origin
  sign-in (full console rewrites remain C5e). `scripts/build-web.sh --check`
  path (`scripts/build-web.sh:25`) unchanged unless Cut4a moved the tree.
- Rollback: fixture/docs only; runtime already shipped at C5c-5.

## 5. Per-step acceptance gates (exact commands, run from repo root unless noted)

Common web gate (steps touching the page or its client contract):
`cd device/console/web && npm ci && npm run typecheck && npm test` then
`node --test scripts/test-guard.node.mjs`, then from repo root
`./scripts/build-web.sh --check`. CI's `console-web` job
(`.github/workflows/ci.yml:270`) is the same sequence plus
`npm run gate:browser` (`ci.yml:319`), which additionally needs
`cd tools/playwright && npm ci && npx playwright install --with-deps chromium`
first (per `ci.yml` steps). Read exit codes, not output lines (CI header,
`ci.yml:2`).

| Step | Gates (all must exit 0) | Expected evidence |
|---|---|---|
| C5c-0 | `cargo test --manifest-path device/Cargo.toml -p summrise-device` (fixture present, initially red at sign-in — record the failure text) | Red fixture proves the console dependency; dependent C5b state recorded |
| C5c-1 | `cargo test --manifest-path device/Cargo.toml -p summrise-device -p summrise-console-page`; entry auth suite pins (`auth/tests.rs`: exchange `:224`, bad credential `:269`, rotation `:401`, member-never-owner moved test) | Sign-in works with console link unconfigured; no `auth.exchange` frame reaches a console channel in test doubles |
| C5c-2 | `cargo test --manifest-path device/Cargo.toml -p summrise-device`; new parity test: cross-site `GET /next` refused, code unspent, then valid redeem succeeds once, second redeem refused | Login-link round-trip with no console process; expired-code refusal unchanged |
| C5c-3 | `cargo test --manifest-path device/Cargo.toml -p summrise-device -p summrise-console-page`; `./scripts/build-web.sh --check`; web gate above | Page + `/events` + identity doc served at entry origin; manifest fail-closed parity test green both origins |
| C5c-4 | `cargo test --manifest-path device/Cargo.toml -p summrise-console -p summrise-device`; `cd device/console/web && npm run typecheck && npm test` | No silent session mint on page load; sign-out works without edge-logout URL; Access test cases deleted only with their replacement behavior pinned or ruled retired |
| C5c-5 | Full CI device-job cargo line (`ci.yml:83` shape, still including `-p summrise-console` — crate deletion is C5d) and clippy line (`ci.yml:156` shape, `-D warnings`); `grep -rn "sessions\.json" device/console/src` → **0 matches**; `grep -n '"/auth"\|"/session"\|"/logout"\|"/next"' device/console/src/http/console.rs` → **0 matches**; fixture (C5c-0) green with `find <data-dir> -name sessions.json` empty | Route table shrinks by exactly 4 paths (60 → 56 entries + flag mint); `routes_doc` test green against updated doc |
| C5c-6 | `./scripts/check.sh`; `npm run gate:browser` (device-origin leg PASS: sign in → pty marker → token rows, per `ci.yml:319` step name); two-device no-console fixture | Spec C5c gate verbatim: "sign-in → page → call flow with no console process; `gate:browser` PASS against a device origin; no `sessions.json` is created anywhere" |

Test-count discipline: suites print their own `test result: ok. N passed`
lines and they move as tests are deleted/moved in C5c-5 — judge by exit
code plus the named pins above, never by an expected total restated here.

## 6. Risks and stop conditions

- **C5b slips.** Without device-control minting there is no lawful sign-in
  home (spec §4 B1 rule). Stop at C5c-0; never point the entry at a
  "temporary" console-like device service.
- **Access-fronted deployments.** If any production console origin relies
  on Cloudflare Access silent sign-in (`web_access.rs:142` behavior) and
  the Lead will not retire it, C5c-4 STOPs and entry Access verify becomes
  its own scheduled slice. Typed-token/code sign-in at the entry must be
  rehearsed with that operator before C5c-5 ships.
- **Browser identity consumers outside the page.** `new_session` callers in
  member join (`members.rs:180`) and the mint dual-read (`operator.rs:214`)
  still need console sessions until C5b moves them. C5c-5 before that move
  breaks member join — the §1.2 list is the checklist; anything unlisted
  found by `grep -rn "new_session\|cookie_session\|load_sessions" device/console/src`
  during C5c-5 also STOPs the step until owned.
- **Login-link in the wild.** Bookmarked/emailed `?code=` URLs and `/next`
  links live two minutes (mint TTL at `main.rs:106`), so cutover pain is
  bounded — but support text must say codes minted by the old console do
  not redeem at the entry after C5c-2. No code migration.
- **One-time re-sign-in wave.** Deleting console sessions signs every
  browser out of the console origin once. Expected and acceptable; entry
  sessions are a separate store (`entry-sessions.json`) and survive.
- **Cookie parity.** Console session cookie was `HttpOnly`, `SameSite=Lax`,
  `Secure` per TLS/`SUMMRISE_CONSOLE_SECURE_COOKIE` (`console.rs:93`);
  entry assertion+refresh cookies must match or beat that (`auth.rs:165`
  constructor) — verify in C5c-1 tests, including the plaintext-dev
  exception not silently widening.
- **Cut4a assumption wrong.** If Cut4a lands mid-C5c, anchors B6/`build-web.sh:25`
  move; re-grep before C5c-5. If Cut4a is cancelled, C5d becomes impossible
  as spec'd — escalate, do not absorb the page move into C5c silently.
- **Audit continuity** (spec §4): the joined Activity view leans on console
  audit today. C5c does not delete the audit store (C5d/J scope), but the
  C5c-6 fixture must show the page at entry origin still rendering its
  event stream (`/events` parity, C5c-3) — if it cannot, stop before C5c-5.

## 7. Spec drift found (baseline 04d50d1f vs 2026-12-13 spec / C5de inventory)

- **D1 Route registration mechanism.** Spec §1 counted "61 `.route(...)`
  mounts … plus the flag-gated mint route at `:401`". Now: one `Vec` table
  `control_route_table` (`console.rs:238`) with 60 path entries
  (`console.rs:241`–`console.rs:407`), mint pushed at `console.rs:412`
  (`assertion.rs:29` `MINT_PATH`), folded at `console.rs:447`. Exactly one
  literal `.route(` remains (the fold). Deletion in C5c-5 is table-row
  removal, not mount removal.
- **D2 B-glue anchors moved.** Spec: build `page_host.rs:76-103`, gate
  `:115-131`. Now: `build_page` `page_host.rs:84` (ends `:122`), new
  `page_trust` `page_host.rs:129`, `operator_gate` `page_host.rs:159`.
- **D3 C route lines moved.** Spec: `console.rs:232-239`. Now:
  `console.rs:243`–`console.rs:250`.
- **D4 Entry exchange location/shape.** Spec row C cites "`entry.rs:1-16`"
  reusing handlers. Reality: doc contract `device/console/src/entry.rs:7`,
  implementation split to `entry/bootstrap.rs:21` (exchange), `:59`
  (refresh), `:134` (mint), `:196` (rotation).
- **D5 console-page monolith split.** Inventory (baseline `7e67610f`) cites
  `device/console-page/src/lib.rs:66` page embed, `:253` icons, `:522`
  `route_paths`. Now `lib.rs` is 166 lines: embed `stamp.rs:9`, icons
  `static_page.rs:20`, `route_paths` `events.rs:86`, re-export `lib.rs:25`.
- **D6 Identity surface wider than spec row C.** Spec C lists
  `/auth` `/session` `/logout` `/next` + `--login-link`. Measured extras:
  silent Access minting (`proxy.rs:89`), trusted-proxy identity
  (`proxy.rs:16`), member join-code sessions (`members.rs:180`), mint
  dual-read session fallback (`operator.rs:214`), peer session leg
  (`peer.rs:84`). §1.2/C5c-4/C5c-5 account for each.
- **D7 `gate:browser` is stub-origin, not device-origin.** The gate answers
  console routes from Playwright stubs (`device/console/web/scripts/browser-gate.mjs:6`
  doc) on an ephemeral `127.0.0.1` port (`browser-gate.mjs:1309`); even
  `/entry/identity` is stubbed with a comment admitting the loopback
  console has no such route (`browser-gate.mjs:729`). Spec C5c's gate
  wording ("against a device origin") needs the new leg in C5c-6.
- **D8 C2 "ready" is half-landed.** Spec §0/§2 treat page decoupling as
  done-ready. In-tree: entry *serving* landed (`mod.rs:230`, `door.rs:205`)
  but entry *sign-in* still requires the console link (`mod.rs:235`,
  `link.rs:219`). Page and identity leave at different steps (C5c-3 vs
  C5c-1) precisely because of this.
- **D9 Cut4a not landed** (assumption, §2): `stamp.rs:9`,
  `static_page.rs:20` still embed from `device/console/...`. Any plan text
  assuming `device/console-page/web` exists is wrong on this tree.
- **D10 C5a/C5b not landed; B1 ruling implemented only as config.** Cutover
  default-off (`cutover.rs:31`); console mint + operator-token verify still
  live (`bootstrap.rs:134`, `session.rs:152`). Subkey custody exists as
  flags/pins (`flags.rs:10`, `subkey.rs:53`) — necessary, not sufficient.

Verified non-drift: `docs/CONSOLE-ROUTES.md` is still 257 lines with C rows
at `:58`–`:61`; CI cargo line is still `ci.yml:83`; console-page doc contract
`lib.rs:1-12` unchanged in substance.

## 8. Method

Read-only measurement on main `04d50d1f` in worktree
`/home/zss/wt-c5c-plan`: retirement spec §1–§3 and §6; C5de inventory §2.6,
§6; `grep -n` sweeps over `device/console/src`, `device/console-page/src`,
`device/device/src/entry`, `device/console/web/src`,
`device/console/web/scripts/browser-gate.mjs`, `docs/CONSOLE-ROUTES.md`,
`.github/workflows/ci.yml`, `scripts/build-web.sh`; targeted reads of
`page_host.rs`, `console.rs` route table + router, `auth.rs`, `session.rs`,
`login_link.rs`, `identity.rs`, `entry/bootstrap.rs`. Every in-text anchor
was re-checked after writing (§7 method note in the commit report).
