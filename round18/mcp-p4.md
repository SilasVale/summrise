# MCP P4: stable readable tool names beside the hashed ones

Branch: `feat/r25-mcp-stable-names` (base `eb33f1e4`). Scope: `device/console/src/mcp.rs`,
`device/console/src/http.rs` (two call sites), `device/device/src/mcp.rs`.

## Where the hash comes from (finding)

The 12-hex suffix is **not generated in this repository**. The DSH MCP client derives the
model-facing name in `dsh-mcp-client/src/tools.ts::publicToolName`: it builds
`mcp__<serverName>__<rawName>`, replaces characters outside `[A-Za-z0-9_-]`, and when that
replacement (or a 64-char truncation) changed anything it appends
`_<12 hex of sha256(serverName + "\0" + rawName)>`. `runs.exec` contains a dot, so the model sees
`mcp__summrise__runs_exec_6400c3751b51`. Nothing in `device/**` names a tool with a hash; the device
and console speak `runs.exec`.

## Design choice

**Additive alias, never a rename.** The device's dotted name stays the wire name and the existing
entry in `tools/list` is left byte-for-byte unchanged, so every name an existing client already
holds keeps working. Beside it the aggregate endpoint advertises the already-legal flattened name
(`runs_exec`), which the harness registers verbatim with no hash. Why this and not a rename: the
public name is a function of the raw name, so removing `runs.exec` from the list would unregister
`mcp__summrise__runs_exec_<hash>` from every client that cached it; an addition cannot do that.

- `device/console/src/mcp.rs`
  - `stable_alias(name)`: dots to underscores; `None` when nothing changes.
  - `add_tool_aliases(&mut tools/list result)`: after the grant filter, for every dotted tool whose
    alias is not already a listed name, append a clone with `name` = alias and a description that
    starts ``Stable alias of `<device name>`: the same tool and arguments.`` A collision is skipped
    (a duplicate public name would make the harness refuse the whole server), never minted.
  - `resolve_tool_alias(&mut tools/call, allowed)`: only when the presented name is not permitted
    (so an exact or wildcard permission always wins), and only when exactly one allowed tool
    flattens to it, rewrite `params.name` to that device tool. Ambiguous names are left for the
    ordinary 403 rather than guessed.
- `device/console/src/http.rs`: the rewrite runs in `proxy_reply` before the permission check and
  the audit; the alias listing runs only on `/mcp/all`, after `add_device_argument`, so the
  per-device `/mcp/:id` list is exactly what the device sent.
- `device/device/src/mcp.rs`: `alias_target(name)` makes the device itself accept the alias in
  `execute_call` (all doors: `/mcp`, console channel, mesh). Exact registry or plugin name wins;
  a flattened name two registry tools would share resolves to neither. The audit and journal keep
  the real tool name.

## Behavior table

| Request | Before | After |
| --- | --- | --- |
| aggregate `tools/list`, `runs.exec` granted | `runs.exec` | `runs.exec` (unchanged) + `runs_exec` (stable alias) |
| aggregate `tools/list`, alias collides with a real name | n/a | no alias for that tool; originals unchanged |
| aggregate `tools/call` `runs_exec`, grant names `runs.exec` | 403 `tool_not_permitted` | rewritten to `runs.exec`, forwarded, same device behavior |
| aggregate `tools/call` `runs_exec`, wildcard grant | device unknown-tool | device resolves to `runs.exec` |
| `tools/call` `system_net_test`, grant names it exactly | exact tool | unchanged: exact permission wins |
| `tools/call` `runs.exec` | works | byte-identical path, no rewrite |
| `tools/call` unknown name | 403 / unknown tool | unchanged |
| per-device `/mcp/:id` `tools/list` | device list | unchanged (no aliases added) |
| device direct `/mcp` `runs_exec` | unknown tool | resolved to `runs.exec` |

## Tests

- `device/console/src/mcp.rs` unit: `a_dotted_tool_is_listed_beside_its_stable_alias` (legacy entry
  unchanged, alias schema shared, description names the device tool),
  `an_alias_that_would_collide_is_skipped`, `only_a_dotted_name_gets_an_alias`,
  `a_permitted_alias_is_rewritten_to_the_device_tool`, `an_exact_tool_name_is_never_rewritten`,
  `an_ambiguous_alias_is_left_for_the_permission_check`,
  `an_unknown_name_and_a_non_call_are_left_alone`.
- `device/device/src/mcp.rs` unit: `a_stable_alias_names_the_registry_tool` (`runs_exec` ->
  `runs.exec`, `files_read` -> `files.read`, exact names and unknowns untouched).

## Acceptance

- `cargo test -p summrise-console` -> ok: 357 + 1 + 314 + 16 + 7 passed, 0 failed (2 ignored).
- `cargo fmt -p summrise-console -p summrise-device -- --check` -> FMT_OK.
- `cargo clippy -p summrise-console --all-targets -- -D warnings` -> exit 0.
- `cargo test -p summrise-device --bin summrise-device mcp::tests::a_stable_alias_names_the_registry_tool`
  -> ok. The `mcp::` device run also has `browser_tools_round_trip_through_mcp` failing because
  headless Chrome did not start in this environment (pre-existing/environmental, unrelated).

## PR / merge

- PR: #177 (https://github.com/SilasVale/summrise/pull/177)
- Merge sha: `59088b86` (squash, merged to main)
