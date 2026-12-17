# Summrise

`device/` is the runtime; the approved design record is `docs/design/` and the old dated loop
records were removed in the 2026-12-17 cleanup (git history only); the local page, landing page,
gates and tools live beside them
(`device/console-page/web`, `landing/`, `scripts/`, `tools/`) — see `device/README.md` for the
runtime map.

**THE PRODUCT STATEMENT IS `docs/PRODUCT.md`** — the one sentence, the model (Capability, Device,
Session, Record, Reachability), the page shape (one local page: Machine's six tabs, Fleet only
when joined) and the design rules. A UI change that has not read it is a guess. The approved
architecture for the page and the self-hosted group is
`docs/design/2026-12-17-local-first-group-architecture.md`; it supersedes the hub-entry and
public-console operator surface of the earlier capability-hub plan (removed from the tree; git
history only). The build/run map is
`docs/OPERATIONS.md`, not the README (the README is the product front page). This file carries only
the rules that are not reliably discoverable from the tree, plus one-line pointers to the files that
now own the rest.

**READ THE CURRENT STATUS FIRST.** [docs/design/2026-12-17-local-first-status.md](docs/design/2026-12-17-local-first-status.md)
is the living handoff: what is landed on `main` (slice 1 and the slice-2 group work), known defects
and follow-ups, the confirmed 2.2.0 canary boundaries and the next steps. [docs/README.md](docs/README.md) is the
document index: it lists the current documents; the old dated designs, superpowers
plans/specs/reviews, per-release notes, the 2.1.0 release procedures and the M6 `deploy/` runbooks
were removed from the tree in the 2026-12-17 cleanup and survive only in git history — they are not
current instructions. In particular: the public console / hub-entry sign-in, the 2.1.0 draft
(`486080015`, tag `v2.1.0`, held and obsolete), and the M6 nginx/private-HTTP cutover are retired or
held; do not follow old docs or old code paths for them. `console.saisi.online` stays only as
transitional legacy until the 2.2.0 canary proves; it is not part of the product.

**THE REPOSITORY IS WRITTEN IN ENGLISH** — commits, comments, docs. **TALKING TO THE OPERATOR IS IN CHINESE.**

**READ THE EXIT CODE, NOT THE OUTPUT.** Pass lines differ per suite — cargo: `test result: ok. N passed`;
npm/vitest have their own lines — and grepping for the wrong line returns nothing, which looks exactly
like a suite that passed silently. `.github/workflows/ci.yml` (header, lines 2–3) owns this fact; the
`console-web` job also runs the classification test for `device/console-page/web/scripts/test-guard.mjs`
because a vitest summary can print pass counts and still exit 1.

**RUN THE COMMAND THE OTHER END RUNS.** A local check that is not CI's check is not the same check.
`scripts/check.sh` reads the `device` job's single-line steps — cargo, `./scripts/*`, and the node
gates including `node scripts/check-no-console.mjs` and `node scripts/check-brand-assets.mjs` — out
of `ci.yml` instead of copying them, so those cannot drift behind CI (multi-line `run: |` blocks are
not replayed); for
the local page the other end is the `console-web` job including its real-browser gate
(`npm run gate:local`, wired into CI's `console-web` job), not a jsdom run alone. The old
`gate:browser` / `gate:device` / `gate:destructive` scripts were removed in the 2026-12-17 cleanup;
they targeted the retired sign-in or the pre-local-first page and are not current proof.

**PREFER RUST.** The runtime is Rust (`device/` workspace); a change that adds another language needs
a reason, not a habit. The deliberate exceptions are the local page (`device/console-page/web`, React/TypeScript),
the landing checks (`landing/`) and the gate/tooling scripts (`scripts/*.mjs`, `tools/playwright`).

**WINDOWS IS THE TARGET.** The lifecycle suite runs on `windows-latest` only (the `device-windows` job
in `.github/workflows/ci.yml`). `cargo xwin check --workspace --target x86_64-pc-windows-msvc` is the
Linux-side compile check (see `device/README.md`), not execution proof. Full statement: `ci.yml` header
and `docs/OPERATIONS.md`. A provisional `device-macos` job in the separate `macos smoke` workflow
(`.github/workflows/macos-smoke.yml`; `continue-on-error: true`) reports macOS smoke evidence
without blocking a merge.

**THE DISK IS THE CONSTRAINT, NOT THE CPU.** `device/target` grows after a full run; clean it. Owned
by the `.github/workflows/ci.yml` header.

**LANES AND PROCESS ARE LEAN.** No fixed subagent count and no mandatory autonomous-loop ceremony:
use only the lanes the work needs, read the current tree before editing, run the relevant gates and
read exit codes, and commit only logically complete states. Never commit a broken tree.

**THE LOCAL PAGE IS REACT 19, BUILT INTO ONE HTML FILE.** `device/console-page/web` is the operator's page
(`device/console-page/web/package.json`); Vite builds `dist/index.html`, the `console-page` crate embeds it
with `include_str!` (`device/console-page/src/stamp.rs`, `REACT_PAGE`) as its embedded static page role,
the device runtime serves it on this machine's local origin
`http://127.0.0.1:<device-port>/`, and there is no Node at runtime. A page change is a change in that
tree followed by `scripts/build-web.sh --check` — CI's `console-web` job runs the same freshness check
and fails on a stale committed bundle. There is no login route (`/next`, `/auth`, `/logout`), no
operator token or session cookie, and no public console origin; the loopback listener and the
same-origin gate are the local proof. The maud pages behind the old console shim were deleted on
2026-11-04 (`docs/OPERATIONS.md`); do not resurrect them — the flag-gated server-rendered shell that
briefly sat behind `SUMMRISE_CONSOLE_RUST_PAGE=1` was removed when the React page became the only
operator surface. The local-first page is landed on `main` (`device/console-page/web/src/local/` +
`device/console-page/web/src/local/local.css` + `device/console-page/web/src/localApi.ts`,
`device/console-page/web/src/localDoor.ts`, `device/console-page/web/src/localRoutes.ts`), and the
legacy hub-entry page and old-mode tests in the same tree are still retained; retiring them and the
`check-no-console` allowlist is a follow-up (slice 2 did not remove them).

**BRAND: ONE LIGHT MARK.** The approved brand mark is the **light** variant — white rounded tile
`#FFFFFF`, ink border and squared S `#121214`, orange sun arc `#e8590c` (canonical
`device/console-page/web/src/logo.svg`). Landing favicon/header/footer/OG, desktop tray/taskbar/
window/package icons, the installer icon and the embedded page icons all use this light mark; do
not reintroduce the dark ink tile or the old orange sunrise. Landing assets are content-addressed:
change an asset only through the fingerprint flow, and never deploy while the fingerprint/OG/check
state is pending (see the status doc). The cross-tree brand gate is
`node scripts/check-brand-assets.mjs` (regressions:
`node --test scripts/check-brand-assets.test.mjs`): it decodes the desktop/installer/page icons for
the light tile, ink S and orange arc plus byte identity, verifies the landing favicon/OG content
hashes against their names, `landing/public/assets/manifest.json` and the index references, and
rejects the dark tile and the legacy sunrise/terracotta palette. It runs in CI's `device` job and
`scripts/pre-push-gates.sh`.

**THE PAGE'S LOOK IS TESTED, NOT ARGUED.** A styling change that skips these is a guess:

- `cd device/console-page/web && npm ci && npm run typecheck && npm test && npm run build` — CI's
  `console-web` job gates the typecheck, the jsdom suite (a blocking gate, guarded by the test-guard
  classification test), the freshness check and the browser gate. jsdom alone is not a browser proof.
  The page's `npm ci` installs no browser: install the locked tooling and a Chromium first, as CI
  does (`cd tools/playwright && npm ci && npx playwright install --with-deps chromium`).
- `npm run gate:local` in `device/console-page/web` (the script is
  `device/console-page/web/scripts/gate-local.mjs`) — the **local-origin real-browser gate** for the
  landed local-first page:
  onboarding → Use this machine only → six Machine tabs →
  Terminal pty through `POST /api/local/mcp` → MCP access card → not-joined group panel → joined
  member and joined admin → host unreachable/Retry → group-remote machine tabs → narrow window,
  with no login, cookie, public origin or `/fleet*` reads on the local leg. It needs the built
  `dist/index.html` and a Chromium, runs against a fixture backend; CI's `console-web` job runs it
  after the page build. The optional `--device-bin <summrise-device>` real-device leg boots a real
  local-role device and drives the same page against it (run on Linux in slice 1; not part of the CI
  command); `--only real` was not rerun in slice 2, and a real joined-group browser run is canary
  work. The fixture run now has eight legs (`local, join, unreachable, host-down, fleet-error,
  joined, member, group-remote`); the real-process `device/device/tests/group_e2e.rs` proves the
  group path end to end. Evidence from the last runs is in
  `/mnt/build/lanes24/lf-evidence/slice2-page/`, `/mnt/build/lanes24/lf-evidence/slice1-final/` and
  `lf-evidence/local-gate/`.
- **Old page gates and screenshot tooling were removed** in the 2026-12-17 cleanup — the old
  browser/device/destructive/flow/motion/a11y/keyboard/perf/reading-order scripts and the old
  screenshot gallery under `device/console-page/web/scripts/` are in git history only. They targeted
  the retired sign-in page or the old five-surface page; do not resurrect them. The current visual
  evidence is the fixture capture (20 PNGs at 1200×800 white + 760 narrow, covering onboarding, the
  six Machine tabs and the four Fleet pages, under
  `/mnt/build/lanes24/lf-evidence/slice1-final/fixture/`) and `gate-local`'s screenshots (fixture +
  real-device legs); there is no in-repo screenshot tool yet, and the capture script lives outside
  the repo. Look at the rendered page; a change that moves a page nobody meant to touch is the
  finding.
- `scripts/build-web.sh --check` — the committed page is the source; the binary cannot ship
  yesterday's UI silently. It *verifies* the committed wasm through the Rust xtask first (a stale
  `LOGIC_SOURCE.sha256` fails the check); rebuilding it is `./device/console-logic/build.sh`.
- `cargo test -p summrise-console-page` — the token contract
  (`device/console-page/tests/tokens.rs`): the generated sheet must match `device/ui`, and the type
  sizes, spacing rhythm, radii, palette and every text pair the page draws are measured against WCAG
  AA in both themes. The test is the source of truth for the counts — do not restate them here.
  The new local-page palette (`device/console-page/web/src/local/local.css`) is still exempted in
  `device/console-page/web/src/layoutContract.test.ts`; extending `device/ui` and this token
  contract to cover it is a pending follow-up, so a passing old token test does not yet prove the
  local page's contrast. The independent audit measures the drawn pairs directly: the earlier
  `.page-kicker` contrast miss is fixed (local text accent `#b84307`, 5.46:1) and the final audit
  reports 0 contrast failures across its 18 states; see the status doc for the remaining follow-ups.
- `cargo test --manifest-path device/console-logic/Cargo.toml` and
  `cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- console-logic` — the page's pure
  decisions are Rust/wasm, the artifact is committed, and the check fails when a source edit was not
  rebuilt (CI `device` job). `node scripts/check-console-logic.mjs` survives only as `build-web.sh`'s
  fallback when cargo is absent.
- `node scripts/layout-gate.mjs <pages-dir> <width…>` — CI runs it on `landing/public`
  (390, 768, 1280); a page that scrolls sideways fails. The rendered device panel that used to be
  its second subject retired with Panel S4.

**THE PAGE'S SHAPE IS ONE LOCAL PAGE — MACHINE + FLEET (WHEN JOINED).** One left rail, one page:
the rail carries the brand, the machine selector, **Machine** with six tabs — Terminal, Screen,
Files, Runs, Tools and Machine — then **Fleet** with Overview, Machines, Activity and Access only
while this machine belongs to a group, and a group footer. Group facts live on the page: the topbar
group chip opens the group panel, the rail footer names group/host/role/member count, and Fleet
Access carries the AI-client tokens and MCP endpoints. Onboarding is one card with three choices —
`Use this machine only`, `Create a group`, `Join a group`. There is no sign-in page, no operator
token input or session cookie, no public console origin, no second navigation rail, no mobile bottom
bar and no separate Ops tree. The exact widths and breakpoints live in
`device/console-page/web/src/local/local.css` and the components under
`device/console-page/web/src/local/` (the retained hub-mode/legacy styling lives in
`device/console-page/web/src/app.css` and `device/console-page/web/src/Rail.tsx`) — do not restate
the numbers here; re-read the local files before relying on
this paragraph. Each navigation group carries exactly one `aria-current="page"`: the rail Machine
nav and the workspace tab strip each mark the active tab, and the Fleet nav marks the active Fleet
page (the strip is absent there); `gate:local` asserts this strictly.

**THE GROUP BACKEND IS LANDED (SLICE 2).** The approved group transport is mesh RPC + a
loopback-only group host (no private HTTP group API, no nginx change in the 2.2.0 canary). The group
backend, page group contract, desktop tray group state and real-process `group_e2e` are landed on
`main` in the slice-2 commits (`git log --oneline 7e5bb167..main`); the detailed v1 canary
boundaries, what slice 2 did and did not retire, and the remaining follow-ups are in
[docs/design/2026-12-17-local-first-status.md](docs/design/2026-12-17-local-first-status.md). The hub
boots through `EntryMode::GroupHost` and mounts only `/health`, `/mcp`, `/mcp/all`, `/mcp/:device`
and the pre-assertion `POST /devices` row (no page, auth, session or control mount). Do not
re-enable control-fact auto-learn of `host_peer_id`: it is replayable and stays disabled for 2.2.0
(explicit group address from join or an upgrade-seeded <data>/group-client.json only). The legacy
hub-entry runtime/page, the remaining old-entry tests and the `check-no-console` allowlist
exemptions are still in the tree; retiring them is a follow-up, not landed work.

**NO LOGIN, NO OPERATOR TOKEN, NO COOKIE, NO PUBLIC CONSOLE.** The page is served only on this
machine's loopback origin behind the loopback/same-origin gate; the local OS account is the operator
boundary. Never reintroduce an operator-token input, login route, operator session cookie or
`console.saisi.online` runtime reference. AI tokens are AI-client credentials (the install token for
local `/mcp`, a fleet token for group `/mcp/all`) and never grant page admin rights; group admin is a
per-device role at the group host, and admin pairing is local-machine pairing. The static gate is
`node scripts/check-no-console.mjs` (regressions: `node --test scripts/check-no-console.test.mjs`):
five rules scan the active runtime, page, desktop, landing and CI surfaces for the retired public
console origin, console service, operator login routes, token/cookie/login-link stores and sign-in
UI. Its allowlist is scoped to the retained legacy hub-entry code (and the committed bundle that
still includes it); 19 exemptions remain at the slice-2 landing and retiring them with the old
entry/page mode is a follow-up. An exemption that matches nothing fails the gate. It runs in CI's
`device` job and `scripts/pre-push-gates.sh`.
