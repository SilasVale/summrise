# Summrise

`device/` is the runtime; `docs/superpowers/specs/` is the design record; the operator page,
landing page, gates and tools live beside them (`device/console-page/web`, `landing/`, `scripts/`,
`tools/`) — see `device/README.md` for the runtime map.

**THE PRODUCT STATEMENT IS `docs/PRODUCT.md`** — the one sentence, the model (Capability, Device,
Session, Record, Reachability), the five surfaces and the fourteen design rules. A UI change that has
not read it is a guess. The plan of record is `docs/design/capability-hub-2026-11-02.md` (named in
the `docs/PRODUCT.md` header); the build/run map is `docs/OPERATIONS.md`, not the README (the README
is the product front page). This file carries only the rules that are not reliably discoverable from
the tree, plus one-line pointers to the files that now own the rest.

**THE REPOSITORY IS WRITTEN IN ENGLISH** — commits, comments, docs. **TALKING TO THE OPERATOR IS IN CHINESE.**

**READ THE EXIT CODE, NOT THE OUTPUT.** Pass lines differ per suite — cargo: `test result: ok. N passed`;
npm/vitest have their own lines — and grepping for the wrong line returns nothing, which looks exactly
like a suite that passed silently. `.github/workflows/ci.yml` (header, lines 2–3) owns this fact; the
`console-web` job also runs the classification test for `device/console-page/web/scripts/test-guard.mjs`
because a vitest summary can print pass counts and still exit 1.

**RUN THE COMMAND THE OTHER END RUNS.** A local check that is not CI's check is not the same check.
`scripts/check.sh` reads the `device` job's single-line cargo steps and its `./scripts/*` shell steps
(plus `check-architecture`) out of `ci.yml` instead of copying them, so those cannot drift behind CI
(multi-line `run: |` blocks are not replayed); for
the console page the other end is the `console-web` job, including its real-browser gate
(`npm run gate:browser`), not a jsdom run alone.

**PREFER RUST.** The runtime is Rust (`device/` workspace); a change that adds another language needs
a reason, not a habit. The deliberate exceptions are the console page (`device/console-page/web`, React/TypeScript),
the landing checks (`landing/`) and the gate/tooling scripts (`scripts/*.mjs`, `tools/playwright`).

**WINDOWS IS THE TARGET.** The lifecycle suite runs on `windows-latest` only (the `device-windows` job
in `.github/workflows/ci.yml`). `cargo xwin check --workspace --target x86_64-pc-windows-msvc` is the
Linux-side compile check (see `device/README.md`), not execution proof. Full statement: `ci.yml` header
and `docs/OPERATIONS.md`. A provisional `device-macos` job in the separate `macos smoke` workflow
(`.github/workflows/macos-smoke.yml`; `continue-on-error: true`) reports macOS smoke evidence
without blocking a merge.

**THE DISK IS THE CONSTRAINT, NOT THE CPU.** `device/target` grows after a full run; clean it. Owned
by the `.github/workflows/ci.yml` header.

**THE CONSOLE PAGE IS REACT 19, BUILT INTO ONE HTML FILE.** `device/console-page/web` is the operator's page
(`device/console-page/web/package.json`); Vite builds `dist/index.html`, the `console-page` crate embeds it
with `include_str!` (`device/console-page/src/stamp.rs`, `REACT_PAGE`) as its embedded static page role,
the device entry serves it, and there
is no Node at runtime. A page change is a change in that tree followed by `scripts/build-web.sh --check`
— CI's `console-web` job runs the same freshness check and fails on a stale committed bundle. The
entry is the page origin at `/` and `/app`; `/next` is the entry's login-code route (a `?code=` query
on `/` is forwarded to it). The maud pages
behind it were deleted on 2026-11-04 (`docs/OPERATIONS.md`); do not resurrect them — the flag-gated
server-rendered shell that briefly sat behind `SUMMRISE_CONSOLE_RUST_PAGE=1` was removed when the
React page became the only operator surface. The device's own local page at `/` is separate from
the entry page.

**THE PAGE'S LOOK IS TESTED, NOT ARGUED.** A styling change that skips these is a guess:

- `cd device/console-page/web && npm ci && npm run typecheck && npm test && npm run build` — CI's
  `console-web` job gates the typecheck, the jsdom suite (a blocking gate, guarded by the test-guard
  classification test), the freshness check and the browser gate. jsdom alone is not a browser proof.
- `npm run gate:browser` (in `device/console-page/web`) — the Playwright browser gate CI runs: sign in,
  open a pty in a real Chromium, read the marker back, count the token rows. The page's `npm ci`
  installs no browser: install the locked tooling and a Chromium first, as CI does
  (`cd tools/playwright && npm ci && npx playwright install --with-deps chromium`).
- `npm run gate:device` (in `device/console-page/web`) — the device-origin browser gate: boots a
  throwaway hub-role `summrise-device` fixture, signs in through a real one-time login code on the
  entry, drives the embedded page in real Chromium to open a pty and read a typed marker back, joins
  every `/mcp` call to its audit ingress + allow begin/end rows (no console binary), then drives the
  Files work-txn flow: the hidden work pty and persistent work transaction (`files.write` upload
  with `files.list` refresh riding the same top-level `txn`), proves the uploaded bytes on disk and
  the hidden session absent from the page's tabs/cards, and re-reads the work audit one-to-one. It
  also asserts the console is gone from the path (no console process/args, no session store,
  one hash-only entry-session row, spent login code, no console/entry-token stores) and proves the
  local-entry leg (no Access, zero hub reads, closed hub routes 404 `not_found`, `/mcp` 401, no
  session/token/control/audit store). It needs a `summrise-device` built with the public test root
  pin (`GATE_DEVICE_BIN` + `SUMMRISE_CONSOLE_GRANT_KEY`), the page's `npm ci` and a Chromium; CI's
  `device` job runs it with the preinstalled Chrome. It is not a substitute for `gate:browser`: the
  two drive the same page through different origins (real hub entry vs. loopback console fixture).
- `npm run gate:destructive` (in `device/console-page/web`) — the six destructive operator journeys (end a process, remove a machine,
  save a file, the plugin lifecycle, the workspace policy and its device grant, restart the app) through the built page in a
  real Chromium against a loopback fixture; local only for now (no CI step runs it), needing the same built page and Chromium as `gate:browser` above.
- `node device/console-page/web/scripts/screenshot.mjs <tag>` — the rendered gallery in
  `/tmp/console-react-shot/<tag>/`, every destination at 360/390/800/1280 in two passes
  (`docs/PRODUCT.md` design rule 11; also the `ci.yml` header). The harness asks for a light and a
  dark pass, but the page has one light palette, so both render the same theme. Look at it; a
  change that moves a page nobody meant to touch is the finding.
- `scripts/build-web.sh --check` — the committed page is the source; the binary cannot ship
  yesterday's UI silently. It *verifies* the committed wasm through the Rust xtask first (a stale
  `LOGIC_SOURCE.sha256` fails the check); rebuilding it is `./device/console-logic/build.sh`.
- `cargo test -p summrise-console-page` — the token contract
  (`device/console-page/tests/tokens.rs`): the generated sheet must match `device/ui`, and the type
  sizes, spacing rhythm, radii, palette and every text pair the page draws are measured against WCAG
  AA in both themes. The test is the source of truth for the counts — do not restate them here.
- `cargo test --manifest-path device/console-logic/Cargo.toml` and
  `cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- console-logic` — the page's pure
  decisions are Rust/wasm, the artifact is committed, and the check fails when a source edit was not
  rebuilt (CI `device` job). `node scripts/check-console-logic.mjs` survives only as `build-web.sh`'s
  fallback when cargo is absent.
- `node scripts/layout-gate.mjs <pages-dir> <width…>` — CI runs it on `landing/public`
  (390, 768, 1280); a page that scrolls sideways fails. The rendered device panel that used to be
  its second subject retired with Panel S4.

**THE PAGE'S SHAPE IS FIVE SURFACES — Overview · Machines · Activity · Access · Device**
(`docs/PRODUCT.md`, "The five surfaces"; labels in `device/console-page/web/src/Rail.tsx`). There is no
status strip on the hub shell and no sixth destination without a deletion in the same change. The
rail is a labelled sidebar at wide widths, an icon rail in the mid band, and a bottom tab bar below
640 px carrying the five primary destinations (Overview · Machines · Activity · Access · Device),
with the sidebar as a labelled drawer. The exact widths and breakpoints live in
`device/console-page/web/src/app.css` (see also the layout notes in `Rail.tsx`) — do not restate the
numbers here. Device holds six tabs as one tab bar: Terminal, Screen, Files, Runs, Tools and Machine
(Overview and Memory retired); the rail door lands on Terminal, a fleet row opens Device → Terminal,
and the attention row opens the Machine tab. The selected machine is its
own rail group beside the workspace destinations, so a destination click never loses the machine,
and exactly one destination/tab carries `aria-current` at a time — there is no second navigation
rail inside the page. Connect is a sheet, not a destination (`docs/PRODUCT.md`). The rail
labels the fifth destination **Device**, as the product statement calls it; the **Machine** tab
inside it keeps its own name. The gated Ops workspace that was an alternate shell with its own
status bar retired on 2026-12-14; its browser takeover card retired with the Ops surface in S5 P2
(Device > Screen keeps screen capture and the MCP browser controls), and no Ops tree may be mounted
beside the hub shell again.
