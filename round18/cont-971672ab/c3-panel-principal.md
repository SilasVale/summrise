# C3 (L3033): device loopback panel accepts the C1 principal assertion

Branch `feat/c3-panel-principal` (from `main` 4cb79ff8), worktree
`/home/zss/wt-c3-l3033`. One file changed: `device/device/src/http.rs`.
Not pushed.

## Mapping (what existed before)

- Panel gate: `AppState::panel_authorized` (header `x-summrise-panel`, this
  boot's token, served only in the panel HTML meta tag) behind a loopback
  peer check, at every token-gated panel route. `/api/activity` already had
  the dual-read (principal first via `authorize_page_api`, then panel token).
- Principal verification already existed and was reused unchanged:
  `principal::verify_with_key_for_request` (root signature, holder proof
  bound to the request, workspace pin, audience, time, epoch, role,
  freshness, replay), driven by `remote::admit_principal` /
  `ops_console::authorize_with_principal` with target `panel:<device id>`,
  the device pin (`node::current_pin()`), the pinned console root key and
  the process-wide shared replay log. No new cryptography.
- The task pointed at `entry/identity.rs`; on reading, that module is the
  device-signed identity *document*, not principal verification. The entry
  door's session cookie (`entry/auth.rs`) carries only the assertion
  envelope: the entry door builds the holder proof itself, with its own
  holder key, for its own `page:<id>` audience. The loopback panel process
  holds neither that key nor that audience, so the cookie form cannot be
  verified at the panel without new verification code. The reused form is
  therefore the bearer/header form the entry browser door and `/api/activity`
  already read: `x-summrise-principal-credential` carrying a full
  `PrincipalCredential` (assertion + holder proof). Same form, same verifier,
  same flag (`SUMMRISE_C1_VERIFY=1`).

## Change

- New `AppState::panel_authorized_or_principal(headers, binding)`: panel
  token first (short-circuit, so a valid token never burns a proof nonce),
  then principal admission. Only `Admission::Principal` counts - the legacy
  frames-only console grant is not a panel credential.
- Every token-gated panel route now runs that gate with a binding built from
  the actual request: `PageApi{method, path+query, body}` for GETs and
  no-body POSTs; the parsed JSON body for JSON POSTs (terminal
  create/write/resize, browser open/navigate/close/cast-stop, `/api/enroll`
  - these now extract `Json<Value>` and convert to the typed payload, so the
  binding is over exactly the body sent); the form-fields object for the
  form POSTs (`/panel/enroll`, `/api/panel/update`, txn abort);
  `WsOpen(path)` for the `/ops/frames` upgrade, matching that route's
  existing principal binding convention. `/api/activity` already had the
  dual-read and is unchanged. Loopback-only pages (`/`, `/panel`,
  `/activity`) are unchanged: they serve the token, so loopback remains
  their only gate.
- No assertion and no token still answers the same generic 403
  (`unauthorized` / `panel_only`). No audit code was touched: the admission
  writes no row and handlers audit as before, so audit fields are unchanged.
- Test seam: `router_with_browser` gained an optional console-auth override
  (production passes `None`; the default construction, including the replay
  log shared with the MCP service, is byte-identical).

## Tests (3 new, in `http.rs`)

- `a_verified_principal_opens_the_panel_page_and_api_without_the_panel_token`:
  principal-only GET `/panel` 200 (loopback), principal-only GET
  `/api/panel/workspace` 200, same proof replayed -> 403, panel-token path
  still 200.
- `a_bad_member_or_absent_principal_is_refused_at_the_panel`: proof for
  another path -> 403; tampered root signature -> 403; Member role at the
  panel (admin) door -> 403; no credential and no token -> 403
  `unauthorized`.
- `a_verified_principal_opens_panel_posts_bound_to_their_body`: no-body POST
  `/api/panel/browser/stop` principal-only -> 200; JSON POST
  `/api/terminal/create` with a proof bound to a different body -> 403, with
  the correct body binding -> passes the gate.

## Verification (CARGO_TARGET_DIR=/home/zss/.cache/c3-panel-target)

- `cargo test -p summrise-device principal`: 43 passed, 0 failed.
- `cargo test -p summrise-device --bin summrise-device`: 1823 passed,
  0 failed, 3 ignored. (One unrelated flake,
  `capabilities::system::tests::tests_support_a_kill_by_pid_and_by_name`,
  failed once under full parallel load, passed isolated and on the full
  rerun; untouched by this change.)
- `cargo fmt -p summrise-device --check`: clean.
- `cargo clippy -p summrise-device --all-targets -- -D warnings`: exit 0.

verdict: DONE

## Follow-up: `/api/activity` aligned with the panel (4d08abd1)

The activity route now runs the same dual-read as the panel routes: this boot's
panel token is checked first and short-circuits (a request carrying it never
verifies, and so never burns, a principal proof), and otherwise only
`Admission::Principal` is accepted. The legacy frames-only console grant is
refused there: it exists for the ops frames door, and no `/api/activity` client
presents it (the activity page polls with the panel token). With no device id
the route refuses rather than building a malformed `panel:` target.
