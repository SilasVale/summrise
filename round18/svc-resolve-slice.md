# R32 service-resolution slice (A3/A4, third slice)

## Identity
- Branch `feat/r32-service-resolve`, worktree `.superpowers/worktrees/r32-service-resolve`, single
  writer.
- Base `origin/main` = `cd1ab0ff` ("feat(protocol,console,device): register a device's service names
  on its channel (#189)"), which carries the registered directory.
- Code commit `5e6c2cf8`; PR #190 (<https://github.com/SilasVale/summrise/pull/190>); merge sha
  `PENDING` (recorded in the implementer's report - it cannot exist inside the merged commit).

## Keying (workspace isolation)
- `ServiceDirectory` (`device/console/src/directory.rs`) keys rows by `(workspace hex, device id)` -
  the same owner-first key `DeviceRegistry` uses (`devices.rs`). `register`, `replace`, `remove`,
  `resolve`, `list` and `holders` all take `&WorkspaceId`; there is no "any workspace" read, so a
  lookup for workspace B can never return workspace A's row.
- Registration takes the owner recorded on the channel at connect: `ChannelRegistry::owners`
  (filled from `DeviceRegistry::get_for` in `device_channel`, `http.rs`), never a workspace the
  device's frame could name. `register_services` reads it; `open`, `close` and `disconnect` clear
  the row under the same owner.
- `/fleet`'s `services` reads pass `app.principal().workspace`, so the operator list is scoped like
  every other device read (`list_for(workspace)`).
- Two workspaces may hold the same device id and the same service name independently; neither
  resolves the other (`a_workspace_never_sees_another_workspaces_rows`).

## Routing behaviour
- `ChannelRegistry::route_service(workspace, name) -> Vec<String>`: the online devices of one
  workspace that registered `name`, sorted. A row whose channel is silent past `PRESENCE_WINDOW` is
  removed and never routed - presence is the evidence the service is still served.
- Wired where the aggregate MCP `device` argument is resolved (`aggregate_mcp` in `http.rs`). The
  order is: exact device id -> unique device name in scope -> unique service in scope -> the
  existing unknown-device 404. Several in-scope devices offering the name are refused (403,
  `-32001`, detail `device_not_permitted`, like the existing ambiguous device name), and the
  sentence lists bounded candidates via `mcp::device_list_bounded` (10 named, the rest counted).
  Explicit ids and names keep their paths unchanged.
- The token's allowed device list narrows the service matches before the decision, so routing adds
  no reach beyond what the credential already had.

## Tests
- Directory: `a_workspace_never_sees_another_workspaces_rows`,
  `holders_lists_the_devices_of_one_workspace_only` (plus every existing test scoped to a workspace).
- Channels: `route_service_answers_inside_one_workspace_only`,
  `route_service_drops_a_row_whose_channel_is_gone`.
- HTTP unit: `a_service_name_routes_to_the_one_machine_offering_it`,
  `a_service_offered_by_several_machines_is_ambiguous_and_bounded`.
- Console integration: `an_aggregate_device_argument_routes_a_service_name` - a service routes the
  call to the machine that registered it (the audit names that machine), two holders are refused as
  ambiguous with both ids, a name nobody registered is the unknown-device 404.

## Acceptance
From `device/`, all exit 0:

- `cargo test -p summrise-console -p summrise-protocol` - 0 failed (console 390 lib + 316
  integration (2 ignored) + 16 + 7; protocol 20 unit + 5 golden).
- `cargo fmt --check` - clean.
- `cargo clippy -p summrise-console -p summrise-protocol --all-targets -- -D warnings` - clean.

## Follow-ups
- The page's device picker can offer a service name from `/fleet`'s `services` instead of an id.
- The directory is one in-memory map keyed by workspace; a multi-workspace console would mount one
  per workspace rather than share rows.
