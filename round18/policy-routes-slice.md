# Workspace policy routes slice (R36)

Follows `round18/workspace-policy-slice.md`: the profile and its grants were library-level; this
slice exposes them over the console's authenticated operator router.

## Routes (`device/console/src/http.rs`, control router)

| Route | Method | Gate | Answer |
| --- | --- | --- | --- |
| `/workspace` | GET | `OperatorSession` (any member) | `{id, name, policy, principals, granted}` |
| `/workspace/policy` | POST | `OperatorSession` + admin guard | the same view after the change |
| `/workspace/grants` | POST | `OperatorSession` + admin guard | the same view after the grant |

- `GET /workspace` reads the profile in force (`effective_policy`, i.e. an explicit choice or the
  principal-count default), the principal count and the explicit grants. It changes nothing.
- `POST /workspace/policy` body `{"policy":"open"|"strict"}`, `deny_unknown_fields`; any other
  string is refused `400 invalid_policy`. Persists through `Workspace::set_policy`, which writes the
  `workspace.policy` audit row (`actor: session`, `detail: workspace_policy open -> strict; grants=N`).
- `POST /workspace/grants` body `{"device_id":"<64 lowercase hex>"}`, `deny_unknown_fields`. The id
  must be canonical 32-byte hex (`400 invalid_device_id`) and a device this workspace owns
  (`404 workspace_device_denied` for a foreign one, no device content). The list is capped at
  `MAX_WORKSPACE_GRANTS = 64` (`400 grant_limit_reached`). Persists through
  `Workspace::grant_device`, which writes the `workspace.grant` audit row naming the device.

## Guards

- Both writes take the shared `admin_principal` guard: `may_administer` is
  `principal.role == Admin && principal.workspace == this workspace`. A refusal is
  `403 workspace_policy_denied` and is audited as a `denied` row (the authenticated refusal goes to
  `audit.jsonl`, not the denial log).
- The verified operator session is this workspace's admin today (`Inner::principal`), so the
  member / foreign-admin refusal is not reachable over HTTP yet; it is covered at the library level
  (`workspace::tests::only_an_admin_may_set_the_policy...`) and the guard predicate has a unit test
  (`http::tests::only_an_admin_of_this_workspace_may_write_its_policy`) for the day a member
  credential arrives.
- No route widens a token's allow-list: a device channel token is refused `401` on `/workspace`,
  and the aggregate MCP door still applies the profile after the token's own list
  (`permits_call`: credential list AND profile). Cross-workspace calls stay denied in both profiles.
- `Inner.workspace` is now `Mutex<Workspace>` (brief std lock, cloned out, never held across an
  await) plus a `tokio::sync::Mutex` write lock for the read-modify-persist-audit sequence, so the
  live profile is the persisted one.

## Tests

`device/console/tests/workspace.rs` (HTTP-level, in-process router, real sessions):

- `the_workspace_read_answers_the_profile_principals_and_grants`
- `only_a_session_reaches_the_workspace_routes_never_a_device_token`
- `an_admin_sets_the_policy_and_the_change_is_persisted_and_audited` (persisted, survives reload,
  audit row's kind/actor/detail)
- `an_invalid_policy_is_refused_audited_and_changes_nothing`
- `a_grant_is_recorded_persisted_and_audited_once`
- `a_grant_beyond_the_cap_is_refused_and_audited`
- `a_grant_of_a_foreign_or_malformed_device_is_refused_without_content`

## Acceptance

- `cargo test -p summrise-console` -> 0 failed.
- `cargo fmt --check` -> clean.
- `cargo clippy -p summrise-console --all-targets -- -D warnings` -> clean.

## PR / merge

Branch `feat/r36-policy-routes` from `origin/main` (`2d997200`). PR: #193
(https://github.com/SilasVale/summrise/pull/193). Merge sha: reported in the R36 lane report
(the squash merge is the sha on main).
