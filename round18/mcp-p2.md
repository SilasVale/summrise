# MCP P2: one-shot auto-attach for a client's bare `runs.exec`

Branch: `feat/r24-mcp-p2` (base `7b628c34`). Scope: `device/console/src/http.rs`,
`device/console/tests/console.rs`.

## Behavior matrix

| Case | Behavior |
| --- | --- |
| `runs.exec`, no `session`, no `txn` (client token/grant route, `auto_txn=false`) | Console orchestrates `terminal.create{kind:"pty"}` -> `txn.begin{session,purpose}` -> `runs.exec{txn}` -> `txn.commit{txn}`. Result text JSON and `structuredContent` gain `txn`, `session`, `auto:true`. |
| Same, but the run failed (`isError:true`, non-zero exit or timeout kill) | `txn.abort{txn,reason}` then `terminal.close{id}`. No commit. The device's failed answer is still returned. |
| Same, but the exchange timed out / the link failed | `txn.abort` + `terminal.close` (best effort), then the existing timeout/link failure row and response. |
| Explicit `txn` (or `session`) argument | Unchanged: forwarded exactly as today, no create/begin/commit.
| Grant does not permit `terminal.create` | Unchanged: the call is forwarded untagged and the device's own gate answers (today's `session_required` path).
| Device without the transaction tools | The implicit session is closed; the call is forwarded untagged as an old device expects.
| `txn.begin` refused `txn_already_open` (the caller already holds a record) | The device's own refusal is returned as 502 `transaction_unavailable`; the implicit session is closed; the open record is **not** aborted (unlike the console's own cached device txn).
| Page route `/mcp` (`auto_txn=true`) | Unchanged: the lazily begun device-scope transaction as before; no PTY is created for it.

The retry-on-`txn_unknown` path is skipped for a one-shot record: a re-begin would be a second
transaction for the same call. `no_pty_is_created_for_the_gate` stays true: the implicit PTY exists
only for a bare `runs.exec`, never for the gate's lazy transaction on a non-terminal call.

## Tests

- Unit (`device/console/src/http.rs`): `a_bare_runs_exec_is_the_only_one_shot` (bare vs explicit
  txn/session/other tool/empty txn), `a_one_shot_result_carries_its_ids` (both result carriers,
  run facts kept).
- Integration (`device/console/tests/console.rs`):
  `a_bare_runs_exec_rides_an_implicit_session_bound_transaction` - success (ids returned, exactly
  one commit, no close), failure (abort + close, no commit), explicit txn (single untouched frame),
  already-held record (clear refusal, session closed, no abort).

## Acceptance

- `cargo test -p summrise-console` -> exit 0, 0 failed.
- `cargo fmt -p summrise-console -- --check` -> clean.
- `cargo clippy -p summrise-console --all-targets -- -D warnings` -> clean.

## PR / merge

- PR: (recorded on delivery)
