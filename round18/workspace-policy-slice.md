# Workspace policy slice (R35)

Design: `docs/superpowers/specs/2026-12-07-console-device-architecture-design.md` §9.

## Model

`WorkspacePolicy { Open, Strict }` (`device/console/src/workspace.rs`) is stored **with the
workspace** in `<data>/workspace.json` (`policy`, optional) beside the existing id and name. Two
more fields make the policy meaningful and are persisted in the same file:

- `principals: usize` (default 1) - how many distinct principals have joined;
- `granted: [device id]` - explicit per-device grants an admin recorded.

An old `workspace.json` without the fields loads as one principal, no grants, no explicit policy.

## Default rule - computed at read time

`Workspace::effective_policy()` = the persisted explicit policy if an admin set one, else
`WorkspacePolicy::default_for(principals)`:

- **1 principal -> Open** (single-owner workspace, Tailscale's default ACL);
- **more than 1 -> Strict** (explicit grants only).

It is computed at read time from the persisted principal count, not stamped at creation, so a
workspace that gains a second principal is Strict on the next read without a migration. An admin's
explicit choice is persisted and wins, so a profile never silently flips once set.

## Enforcement

The one decision is `permits_call(policy, same_workspace, explicit_grant, credential_allows)`:

1. **workspace boundary** first - a cross-workspace target is refused under Open and Strict,
   grant or not;
2. **profile** - Open admits a same-workspace member; Strict needs an explicit workspace grant;
3. **credential allow-list** - the token's own device list always narrows, in both profiles; a
   profile can never widen it.

Wired at the aggregate MCP door (`/mcp/all`, `tools/call`, `device/console/src/http.rs`), the
path where a service name is routed to a device and a peer device is called: after the token's
allow-list resolves the target, the workspace profile is checked (`permits_device`) before the
grant is minted. A refusal writes a `denied` audit row with `workspace_policy_denied` and answers
JSON-RPC `-32001` without naming another workspace. `principal()` now returns
`Principal::admin(...)`: the verified operator session is the workspace admin.

## Admin-only setter, audited

`Workspace::set_policy(principal, policy, data, now_ms, audit)`:

- refuses `PolicyError::NotAdmin` for a member, or for an admin of another workspace;
- persists the profile into `workspace.json` first, and changes memory only on success;
- appends one audit row: `kind: workspace.policy`, `actor: session`, `detail:
  "workspace_policy open -> strict; grants=N"` (the row's workspace is the workspace the console
  serves; the audit `Entry` shape has no separate workspace column, the detail carries the change).

`Workspace::grant_device(...)` is the admin-only grant writer (same guards, `workspace.grant`
audit row). The HTTP routes over both setters are the next slice; they are library-level here.

## Tests

`cargo test -p summrise-console` -> 0 failed (397 lib + 316 integration + 16 page + 7 workspace +
1 + 0 doc). The twelve `workspace::tests` include:

- `the_default_profile_follows_the_principal_count` (1 vs 2 vs 0);
- `open_admits_a_same_workspace_member_and_strict_needs_a_grant`;
- `cross_workspace_is_refused_in_both_profiles_even_with_a_grant`;
- `the_token_allow_list_narrows_both_profiles_and_never_widens_one`;
- `only_an_admin_may_set_the_policy_and_the_change_is_audited` (member and foreign admin
  refused; persisted profile; audit row's kind/actor/detail);
- `a_grant_is_admin_only_and_makes_strict_admit_the_device`;
- `an_explicit_profile_wins_over_the_principal_default`.

Acceptance: `cargo fmt --check` clean; `cargo clippy -p summrise-console --all-targets -- -D
warnings` clean.

## PR / merge

Branch `feat/r35-workspace-policy`; PR/merge sha recorded in the ledger entry after CI.
