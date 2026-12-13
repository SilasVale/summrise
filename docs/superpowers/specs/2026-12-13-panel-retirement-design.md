# Panel retirement: the device serves the React operator page locally (execution design)

Status: **PROPOSED** - execution design authored by the read-only lane `rev-4` on 2026-12-13, from the
surface audit in `/mnt/build/panel-surface-audit.md` (task-59, main `468366ce`). No code changes land
with this document; it sequences and bounds the slices that do. Line citations are as measured on
2026-12-13 and drift as the tree moves; the decisions and rules are the normative part.

Foundations this design stands on: the audit's route/capability inventory (3 page routes, 36
panel-family routes, React coverage 6 full / 3 partial / 1 read-only, gaps G1-G8), the C1 loopback
console-page mount behind `SUMMRISE_DEVICE_CONSOLE_PAGE=1`
(`device/device/src/http.rs:395-402`, gate at `:1163-1173`), the C2 entry door already serving the
React page statically (`device/device/src/entry/door.rs:203`, `static_router`), and the shell's
fallback rule (console configured and answering, else the device's own panel;
`device/shell/src/console.rs:110-112`).

## 1. Decision

**G8 is resolved by making the device's local surface the React operator page, served by the device
by default.** The loopback semantics do not change — loopback peer only, this boot's panel token,
never a token across a non-loopback hop — only the page that carries them changes. The embedded
page's remaining role is the bootstrap trust root (B5: the token reaches the page, and only the
page, over loopback); it is not retained as a second page track. The Rust shell's fallback stops
naming `/panel` and names the React local route instead. The Electron host's default page follows
the same repoint (§4.3). Everything else follows: the panel page retires in one slice after its
replacements are live, its APIs mostly stay, and its render tests retire with it.

Non-decisions, recorded so slices do not re-litigate them:

- The panel **APIs are not retired with the page** (§5). They are the loopback/data surface the
  device-local React page, the Electron host and the shell may all consume; page retirement is a
  presentation change, not an authorization change.
- No second page track is kept "until ready" beyond the transition slice (§8 S2): `SUMMRISE_DEVICE_CONSOLE_PAGE=0`
  remains as an operator kill-switch back to today's behaviour during one release, then the flag
  and the opt-in mount go away with the page.
- C4 cross-device routing is a dependency of scope, not of order: until it lands, the device-local
  React page serves the **self-device scope** (the DeviceSelfView precedent,
  `device/console/web/src/DeviceSelfView.tsx:17-24`); fleet surfaces remain console-served. The
  retirement does not wait for C4, and must not claim fleet coverage it does not have.

## 2. G1-G7 remediation (each: landing surface, auth/audit invariant, acceptance)

Auth/audit invariant for every item below, unchanged from today: loopback peer + this boot's panel
token (`x-summrise-panel` header or the page meta; minted per boot at
`device/device/src/http.rs:215`, `:2533`), operator actions audited before they take effect
(the handlers' existing order, e.g. abort "audit before end", http.rs:316). Remediation adds UI on
top of existing endpoints wherever one exists; it does not mint new privilege.

### G1 - in-browser enrollment form

- **Today:** panel form (console URL + one-time code + force-replace + allow-plaintext) posts to
  `POST /panel/enroll` (`device/device/src/panel/view.rs:725-771`); React prints only the CLI
  redeem command (`device/console/web/src/App.tsx:1681-1682`).
- **Landing:** a form on the React **Machine tab, device-local context only**, posting to the same
  `POST /panel/enroll` endpoint (retained, §5), with the same four fields and the same outcome
  banner semantics (`?enrolled=1` / `?error=<code>` → banner, http.rs:916-947). The console-served
  page keeps showing the enrollment *command* (it has no business redeeming codes into a device).
- **Acceptance:** browser-gate leg on a device-local page: submit a real one-time code, machine
  links, banner shows success; force-replace rotates and the old console token stops working
  (existing handler semantics, asserted once at API level in the slice).

### G2 - "Check for updates now"

- **Today:** panel form POST `/api/panel/update` (view.rs:671-674); React states no update-check
  tool exists and points at the panel (`device/console/web/src/SystemPage.tsx:253-262`).
- **Landing:** the same endpoint, surfaced as a button on the React Machine tab **in device-local
  context** (the page that can reach loopback), wired into the existing update-status line
  (`#update-status` semantics). Console-served pages keep today's honest line verbatim.
- **Acceptance:** click writes the update-request file (existing handler test) and the status line
  reflects phase/result on reload; console-served page asserts no button is offered.

### G3 - transaction abort (Owner recovery)

- **Today:** `POST /api/panel/txns/:id/abort` behind the two-press confirmation page
  (`device/device/src/panel/actions.rs`, `abort_confirm_form`); no React surface.
- **Landing:** an Abort action on the React Work/Activity txn detail, opening the same two-step
  confirmation shape (first press asks, explicit confirm ends the record), calling the retained
  endpoint. Audit-before-end order is the handler's and does not move.
- **Acceptance:** browser-gate leg: abort a working txn from the React page, audit shows the abort
  line before the end line, work itself is not rolled back (existing handler contract).

### G4 - session record end (distinct from ending a shell)

- **Today:** `POST /api/panel/session/:id/end` ends the Session's working record without closing
  live resources (http.rs:318). React's "End session" stops the shell
  (`device/console/web/src/TerminalWorkspace.tsx:2766`) — different verb.
- **Landing:** a distinctly labelled **"End record"** action beside the Session in React Work,
  calling the retained endpoint; the terminal's End session keeps its meaning and label
  ("End session") so the two are never confused in copy review.
- **Acceptance:** end a record while its terminal stays live (API test), and the React action
  reaches the same state.

### G5 - file before/after diff (session-attributed)

- **Today:** `GET /api/panel/files/diff` returns a bounded before/after diff attributed to a
  session (http.rs:296); React has only diffstat counts (`ArtifactPane.tsx:27-28`).
- **Landing:** a diff pane in React Files (device-local context), consuming the retained endpoint,
  keyed by the selected Session like the panel's trigger (view.rs:347-360).
- **Acceptance:** fixture write → React diff pane shows inserted/deleted content lines; a foreign
  session gets the same no-baseline refusal the API already returns.

### G6 - Operations pane (panel ops projection)

- **Today:** `GET /api/panel/ops` is an always-on loopback projection filtered to the Task-4
  families (`device/device/src/panel_ops.rs:15`); React's OpsWorkspace is console-relayed and
  whole-tree gated by `opsStreamEnabled`.
- **Landing:** an Operations list in the device-local React page fed by the retained
  `/api/panel/ops` endpoint (the same projection, no new server logic). The flag-gated console
  OpsWorkspace stays the remote path; the two are not merged in this programme.
- **Acceptance:** with the gate off and no console, the device-local page lists operation rows
  from a live session-isolated projection (panel_ops' own isolation test stays the contract).

### G7 - local MCP connect facts

- **Today:** panel Machine shows this machine's MCP endpoint, install-token **file path**, the
  read command, and a copyable client config — token never printed (view.rs:600-629). React's
  ConnectSheet is the console-issued endpoint/token surface for remote clients
  (`device/console/web/src/ConnectSheet.tsx:130-138`).
- **Landing:** a "Connect a client on this machine" section in the device-local Machine tab,
  reading the same facts (retained `/api/panel` snapshot or the self-facts the snapshot already
  carries), with the same never-print-the-token rule and copy-config affordance. Console-served
  ConnectSheet is unchanged.
- **Acceptance:** section renders endpoint/path/command with no token bytes in the DOM (asserted),
  copy yields a config containing the `<token>` placeholder, exactly like the panel's.

### G8 - the local surface itself (Lead ruling)

Implemented in §4. Summary: device serves React on loopback **by default** (flag inverted to an
opt-out during transition), shell fallback repoints to the React local route, Electron default
page repoints likewise, and only then does the panel page retire. The C2 entry door's static React
serving needs no change; it is the same page bundle the device mount already stamps
(`summrise-console-page`, http.rs:402-412).

## 3. What "device-local context" means (applies to G1-G7)

A React page is in device-local context when the device itself served it over loopback. Detection
must not be spoofable into gaining panel actions: the deciding fact is server-side (the loopback
mount injects the panel token into the served page's bootstrap slot, the same trust root the panel
page uses today — meta `summrise-panel`, view.rs:368), and device-local-only controls render only
when that bootstrap is present. A console-served copy of the same bundle never receives it and
keeps today's copy (including G2's honest line). No new endpoint is needed for detection: presence
of the injected token **is** the signal, and every action endpoint still re-authorizes per request.

## 4. G8 implementation slices (in order)

### 4.1 S-A: device serves React by default on loopback (depends on G1-G7 landings in the bundle)

- Invert `device_console_page_enabled_for` (http.rs:1167-1173): absent env ⇒ on; `=0` ⇒ off
  (kill-switch for one release). Keep the `/console-app` nest for this slice; root still serves
  the panel. The mount stamps the release version exactly as today (http.rs:402-412).
- Gate: `scripts/check.sh` enumeration unchanged (no ci.yml edit); browser gate's device-local leg
  (new) passes sign-in-free loopback load; `cargo test -p summrise-device` targeted console-page
  tests pass with the new default (the existing env-sensitive tests at http.rs:10292 pin the old
  default and must be updated in this slice, by name in the commit).

### 4.2 S-B: shell fallback repoints to the React local route (depends on S-A)

Change points, all in `device/shell/`:

- `src/port.rs:82-86` — `panel_url()` builds `http://127.0.0.1:<port>/panel`; add/rename to the
  React local URL (`/console-app` during transition, root after S-D), keeping `panel_url` as a
  deprecated alias until S-D if the menu code needs it.
- `src/console.rs:110-112` — `window_url()` fallback arm returns the React local URL; its test
  expectations (`:214-255`) move with it.
- `src/app.rs:454` (fallback comment) and the `--panel` window-only mode (`:172`): the mode stays
  (it is the supported window-only fallback) but documents/opens the React route; the port test at
  `app.rs:1515-1516` asserting the `/panel` suffix is updated to the new suffix by name.
- Electron host (same slice, different tree): `device/desktop-electron/src/main.ts` default
  device page (`desiredPage = "activity"`, :211) and tray rows (:984-985) repoint to the
  device-local React route's Activity surface; the host window panes are unaffected.

Gate: shell crate tests (`cargo test -p summrise-shell`) green; manual/device proof that with the
console unreachable the shell window lands on the React local page (recorded in the slice log);
`device/desktop-electron` test suite green.

### 4.3 S-C: root flip (depends on S-B proven on a real device)

- Loopback `/` serves the React local page (the nest's inner `/` moves to the root router);
  `/console-app` remains as a redirect alias for one release. `/panel` and `/activity` still serve
  the panel page in this slice (bookmarks and any un-repointed caller keep working).
- Gate: full `scripts/check.sh` selected gates (§7) plus a device-local browser pass at `/`.

### 4.4 S-D: page retirement (depends on S-C)

Delete §5's page inventory and §6's render tests in one slice. The kill-switch env and the
`/console-app` alias are removed in the following release slice (S-E), not here, so a bad deploy
can still roll back by flag until the page is gone — after S-D there is no page to roll back **to**,
which is why S-D is last among code slices and carries the heaviest gate (§7).

## 5. Page retirement inventory and API disposition

**Retires with the page (S-D):**

- Page routes (3): `GET /` (local_panel, http.rs:255/884), `GET /panel` (panel_page, :258/916),
  `GET /activity` (activity_page, :263/979). `/activity` bookmarks: redirect to the React local
  Activity surface for one release, then 404 with the routes doc updated.
- Static assets (5): `/panel/xterm.js`, `/panel/addon-fit.js`, `/panel/xterm.css`,
  `/panel/panel-terminal.js`, `/panel/panel-workspace.js` (http.rs:336-380), then the embedded
  assets under `device/device/assets/` (xterm/addon-fit/panel-*.js) once no route references them.
- Page-only rendering: `device/device/src/panel.rs` + `panel/{view,style,facts,actions}.rs`
  rendering paths (`page_with_view`, five views, COPY_SCRIPT, enroll banner assembly,
  `abort_confirm_form`, `update_error_page`), keeping only what an API handler still calls.
- Form action pages as pages: enroll outcome rendering moves to the React banner (G1); the
  update-error answer page (actions.rs `update_error_page`) retires with its form, the POST
  endpoint's JSON/error behaviour becoming the contract.

**Retained (auth unchanged: loopback + panel token, audited as today):**

`/api/panel` (snapshot), `/api/panel/workspace`, `/api/panel/ops`, `/api/panel/files`,
`/api/panel/files/preview`, `/api/panel/files/diff`, `/api/panel/browser` + open/navigate/close/
stop/cast/screenshot/cast-stop (8), `/api/panel/txns`, `/api/panel/txns/:id/abort`,
`/api/panel/session/:id/end`, `/api/runs/:id`, `/api/terminal` + create/write/read/close/resize,
`/panel/enroll`, `/api/enroll`, `/api/panel/update`. Adjacent seams `/journal/read`, `/ops/frame`,
`/ops/frames` are untouched by this programme.

**Cut (ruled here): `/api/activity` legacy stream.** Rationale, measured: the page that polled it
is gone with the page (panel-workspace.js calls `/api/panel/workspace`, never `/api/activity`);
`/activity` the *page* already renders the panel document, not this stream (http.rs:979-993);
no caller exists in `device/desktop-electron`, `device/shell`, the assets, or the React page
(grep-verified at audit). The stream and the `device/device/src/activity/` renderer retire in S-D
together with their tests (§6). If a caller surfaces during S-D's grep gate, the cut slips one
slice — the API is not silently kept.

## 6. Test-surface retirement (from audit §6)

**Delete with the page (S-D):** `device/device/src/panel/tests.rs` (2280 lines, 59 tests — render
contracts), `panel/final_view_tests.rs` (848 lines, 21 tests — five-view rendering),
`render_panel_for_review` (ignored, tests.rs:980 — its only consumers are the layout gate and the
rendered a11y gate below), `scripts/device-ui-semantic.test.mjs` and
`scripts/device-ui-a11y-rendered.test.mjs` (both measure the panel document itself), and the
page-navigation assertions inside `device-ui-browser` acceptance (its API legs repoint per §7).

**Retain, repointed at APIs (S-D or earlier):** `panel_workspace.rs` inline tests (41 — projection
logic survives its renderer; page-shape assertions are deleted, projection assertions stay),
`panel_ops.rs` tests (3), `panel_file_diff.rs` tests (2), http.rs loopback/token gate tests,
`scripts/device-ui-a11y.test.mjs` (39 — measures shared audit logic the React page also uses),
`device-terminal.test.mjs` / `device-activity.test.mjs` API legs. The activity renderer's suite
(`device/device/src/activity/tests/`, 76 tests) retires with `/api/activity` in S-D.

**a11y posture:** the rendered panel a11y gate retires with the page; the React page's own
browser gate (`npm run gate:browser`) is the surviving rendered proof and gains the device-local
legs from §2. No gate is deleted without its replacement named in the same slice.

## 7. Slice sequence and per-slice acceptance gates

| Slice | Content | Gate (all must be green to proceed) |
|---|---|---|
| S0 | G1-G7 landings in the React bundle + device-local context signal (§3) | `bash -n scripts/check.sh`; yaml parse; `device/console/web` typecheck + tests + `gate:browser`; routes-doc test (`device/console/tests/routes_doc.rs`) updated for any new calls |
| S1 | Device default-on React at `/console-app` (G8 S-A) | above + `cargo test -p summrise-device` console-page tests; enumeration reconciliation in `scripts/check.sh` (device job steps unchanged) |
| S2 | Shell + Electron repoint (G8 S-B) | `cargo test -p summrise-shell`; desktop-electron suite; recorded device proof of fallback landing on React |
| S3 | Root flip + `/activity` redirect (G8 S-C) | full `--fast` local gate + device-local browser pass at `/` |
| S4 | Page retirement + `/api/activity` cut + test retirement (§5/§6) | full check.sh (non-fast) in CI; ratchet EXIT0 (caps re-measured in this slice: http.rs and friends shrink, caps only move down with the change); routes-doc updated (panel page routes removed, retained APIs listed) |
| S5 | Kill-switch + aliases removal (next release) | CI green on the removing commit |

Every slice: monolith ratchet (`python3 scripts/check-monolith-ratchet.py`) EXIT0 — slices that
delete code lower the affected caps in the same commit (http.rs will shrink materially in S4;
`device/device/src/http.rs` cap 4860 must be re-measured and lowered then, never raised).

## 8. Risks and open questions

- **Bootstrap token delivery (B5) is load-bearing.** The device-local React page needs the panel
  token the way the panel page got it (loopback-served meta). If the S0 bootstrap design cannot
  keep "token never crosses non-loopback" literally true, S1 does not start; this is the first
  thing to prototype, before any G1-G7 UI.
- **C4 scope honesty.** Until cross-device routing lands, device-local means self-device. Copy and
  the routes doc must say so; S2's device proof must not be recorded as fleet proof.
- **Electron host is a second consumer** of `/activity` and `/panel` (main.ts:211, :984-985).
  S2 repoints it in the same slice as the shell; if its repoint slips, S4 slips — the page outlives
  its longest-lived caller, never the reverse.
- **The kill-switch window (S1-S4)** means two local surfaces briefly coexist. That is accepted
  for one release; S5's removal is what makes "no double page track" true, and S-D's gate must
  state the rollback cost explicitly (flag rollback dies with the page).
- **Open:** whether the retained `/api/panel` snapshot's facts shape should slim to what the
  device-local React page reads (origin-panel facts vs workspace projection overlap). Defer to S4
  measurement; do not slim speculatively in S0.
