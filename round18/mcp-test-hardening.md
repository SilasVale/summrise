# MCP P1 HTTP test hardening

Source list: `round18/o1-mcp-p1-review.md` (tests gap list, commit 7b628c34 / PR #173).
Worktree `.superpowers/worktrees/r36-mcp-hardening`, branch `test/r36-mcp-hardening`, from
origin/main `2d997200`. All tests are in `device/console/tests/console.rs`.

| case | expected (current documented behaviour) | test | result |
| --- | --- | --- | --- |
| a second registered device outside the token's scope | 403, JSON-RPC -32001, "not permitted by this token"; audit `denied`/`device_not_permitted`; the in-scope device is not reached (no frame) | `an_aggregate_call_to_a_second_registered_device_outside_the_scope_is_forbidden` | PASS |
| malformed `params.arguments.device` (`""`, `7`) | 400, -32602, "invalid params: tools/call requires params.arguments.device"; audit `denied`/`missing_device` once per call; never defaulted to the only device | `an_aggregate_call_with_a_malformed_device_argument_is_refused` | PASS |
| `params.arguments: null` | treated as an omitted `arguments`: defaults to the only device in scope; forwarded request keeps the null; audit `mcp` line names the device | `an_aggregate_call_with_null_arguments_defaults_to_the_only_device` | PASS |
| allowed={A,B}, only A registered | omission defaults to A (registered count, not the token's list length) | `an_aggregate_call_defaults_to_the_only_registered_of_two_allowed_devices` | PASS |

Bugs found: none. All four assert behaviour the code already documents.

Reachability note (case 4): no HTTP route leaves a token with allowed={A,B} and only A registered
behind it - creation validates every id (`an_aggregate_token_validates_every_device_in_its_scope`)
and removing a device revokes the aggregate tokens that list it
(`removing_a_device_revokes_the_aggregate_tokens_that_list_it`). The test retires B's row in
`devices.json` on disk between restarts, as an external registry edit would; every assertion after
that is HTTP-level.

Gates (from `device/`):
- `cargo test -p summrise-console`: console 320 passed / 0 failed / 2 ignored; tokens 16 passed;
  workspace 7 passed; doc-tests 0. Exit 0.
- `cargo fmt --check`: clean.
- `cargo clippy -p summrise-console --all-targets -- -D warnings`: clean.

Rebased onto origin/main `d4caa990` (#193) after the base advanced, then re-ran all gates: same
result (console 320 + 398 unit + 16 + 14, 0 failed; fmt clean; clippy -D warnings clean).

PR: blocked - this host cannot reach github.com (git fetch timed out: "Failed to connect to
github.com port 443 after 133794 ms"). The commit is local on `test/r36-mcp-hardening`; no PR or
CI merge was possible.
