# P6: MCP tool description trim (round 39)

Lane: MCP, `summrise-product`. Base: `docs/goal-loop-recovery`.

## How the sizes were measured

A temporary integration test (`device/core/tests/tool_sizes.rs`, deleted before commit) walked
`summrise_core::registry::CAPABILITIES`, and for every tool built the same JSON the device's
`advertised_tools` serves: `{"name", "description", "inputSchema"}`, with the `txn` property
`with_working_txn_arg` injects added to the 36 `Required` tools. It measured
`serde_json::to_vec(...).len()` per tool. 56 tools in total.

## Top 10 by description + inputSchema bytes (before)

| bytes | description | schema | tool |
|------:|------------:|-------:|------|
| 3380 | 614 | 2708 | terminal.create |
| 2514 | 497 | 1963 | forward.add |
| 2194 | 1156 | 986 | txn.begin |
| 1879 | 338 | 1489 | runs.exec |
| 1622 | 399 | 1167 | terminal.read |
| 1543 | 231 | 1258 | monitor.add |
| 1354 | 141 | 1157 | files.write |
| 1205 | 147 | 1005 | files.read |
| 1189 | 220 | 913 | memory.update |
| 1037 | 170 | 809 | system.net_test |

Totals before: 56 tools, 48 489 bytes (name + description + inputSchema; the txn property counted
once per tool with the shorter plugin-tool sentence). The registry sentence was the longer of the
two copies, so the served payload was 50 577 bytes. Sum of the description fields: 11 123 bytes;
sum of the schemas: 34 245 bytes.

The single largest repeated string was the `txn` property description: 36 copies, 12 492 bytes
(26% of the whole payload) with the shorter copy and 14 580 with the longer one.

## Trims (all low risk, no field removed, every parameter still described)

1. `device/device/src/mcp.rs`: the `txn` property sentence existed twice, already drifted (the
   registry copy said "of the right scope ... only a different named session is a mismatch", the
   plugin copy said "pass that id on the calls that name no session"). Both now read one
   `TXN_ARG_DESCRIPTION` const, 370 characters, keeping every rule: a working transaction of the
   right scope, overriding the session's/caller's, a client credential's work is session-bound,
   begin it with `txn.begin {session, purpose}` in a `terminal.create` session, pass it on calls
   that name no session, a different named session is a mismatch, and the console operator, panel
   and install door may ride a device-scope transaction.
2. `device/console/src/mcp.rs`: the `device` argument prose went from
   "The device to act on: an id, or a name unique in this token's scope (...)" to
   "The device: an id or a unique name in this token's scope (...)". The device list itself is
   unchanged, because it is what makes the argument usable.

## Bytes after

- txn property: 370 characters x 36 tools, down from 371 x 36: 36 bytes saved on the registry
  payload; the plugin-tool copy was 345 characters and now carries the full rule (+25). The real
  saving is that the two copies can no longer drift.
- device argument: 11 bytes x 56 tools: 616 bytes saved.
- Total on the registry payload: 652 bytes per `tools/list` (50 577 -> 49 925), about 1.3%.

## What the measurement says about the rest

The surface is already lean: the schemas are structural (`type`, `enum`, `oneOf`, `minimum`,
`maximum`, `additionalProperties`), and the descriptions state limits that tests tie to the
constants. The only repeated redundancy was the txn sentence, and it is now one const. Cutting
more would mean dropping facts (the session-bound rule, the device list) that the brief forbids,
so this is the bounded trim: 652 bytes, not a rewrite.

## Verification

See the PR description for the exact commands and their output.

## PR

PR #209 (branch `p6/mcp-description-trim`, commit 47f91a2295b7): https://github.com/SilasVale/summrise/pull/209
