# MCP `/mcp/:id` workspace policy fix (R41)

Fixes the Important finding in `round18/day-review-20261208.md`: the workspace profile was
enforced only on the aggregate MCP door (`/mcp/all`, `aggregate_mcp`), so a `strict` workspace
was bypassable through the standard per-device door (`/mcp/:id`, `standard_mcp`): a device token
with no workspace grant still reached its device.

## Fix (`device/console/src/http.rs`, `standard_mcp`)

After `resolve_device` - the same ordering as the aggregate door:

1. the credential's own allow-list has already admitted the device (a device token is checked
   against the path's device in `mint_token_scope_from`; a presented grant is verified for it);
2. cross-workspace is already refused under both profiles (`resolve_device` /
   `grant_from_headers_for`);
3. the workspace profile is then checked with `app.workspace().permits_device(&device_id)` - the
   same `permits_call` decision (`WorkspacePolicy::permits` + explicit grant) the aggregate
   `tools/call` path uses.

`open` always permits, so nothing changes there. A refusal writes the aggregate door's audit
facts (`kind: denied`, `detail: workspace_policy_denied`, caller `client`, the token id when a
token authenticated) and answers `403 {"error":"workspace_policy_denied"}` - the same plain
refusal shape as the door's other pre-body workspace refusal (`workspace_device_denied`). Every
other response is identical.

## Test (`device/console/tests/workspace.rs`)

`the_workspace_profile_is_enforced_on_the_standard_mcp_door`, HTTP-level through the in-process
router with a real device token and admin session:

- `open` (the single-owner default): `ping` on `/mcp/:id` -> 200 with `result: {}`;
- the admin sets `strict` via `POST /workspace/policy`: the same call -> 403
  `workspace_policy_denied`, no result, and a `denied` audit row with that detail;
- the admin grants the device via `POST /workspace/grants`: the same call -> 200 again.

Watched RED first: before the fix the strict call answered `200 {"id":1,"jsonrpc":"2.0","result":{}}`
instead of 403. Then GREEN.

## Acceptance

- `cargo test -p summrise-console` -> 0 failed (402 lib + 1 main + 320 console + 16 tokens +
  15 workspace + 0 doc; 2 ignored).
- `cargo fmt --all --check` -> clean.
- `cargo clippy -p summrise-console --all-targets -- -D warnings` -> clean.

## PR / merge

Branch `fix/r41-mcp-id-policy` from `origin/main` (`1dc574e0`). PR: #213
(https://github.com/SilasVale/summrise/pull/213).
