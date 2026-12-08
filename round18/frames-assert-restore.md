# Round 18 minors: exact refusal assertion restored, `retry_after_ms` documented

Source: `round18/day-review-20261208.md` (two Minor findings from the review of
`2d997200..a8e89981`). Worktree `.superpowers/worktrees/r41-frames-assert`, branch
`fix/r41-frames-assert`, from origin/main `1dc574e0`, rebased onto `91c72ffa` before push
(neither touched file moved between the two).

## 1. `device/console/src/ops/frames.rs:2725` - the exact-JSON refusal assertion is back

`#200` (`a8e89981`) replaced `assert_eq!(refusal, json!({...}))` with per-field checks, so an extra
key in the ack passed. `switch_rate_limit_refuses_a_second_switch_without_changing_state` compares
the whole object again:

```rust
// The whole refusal is compared, not its fields one by one: a client acts on this exact
// shape, so an extra key in the ack or inside `next` (and any changed value) must fail.
assert_eq!(
    refusal,
    json!({
        "control": "target",
        "applied": false,
        "reason": "target_switch_rate_limited",
        "next": {
            "action": "wait_and_retry",
            "hint": "a target switch may start a new cast on the device; wait a second and send the same switch again",
            "retry_after_ms": SWITCH_MIN_INTERVAL.as_millis() as u64,
        },
    })
);
```

Not vacuous, measured: adding `ack["next"]["unexpected"] = json!(true);` to the production refusal
made the test fail - left had `"unexpected": true` inside `next`, right did not. The file was then
restored (sha256 `c8180db82b79f43d69829101297a3f8f0b2cf6e8a85c32cd5eda7a795c5afa35`) and the same
test passed.

## 2. `docs/CONNECT-MCP.md` - `retry_after_ms` in the `next` object

The next-step section now says `action`/`hint` are always present, that `tool`/`reason` join them,
and that `retry_after_ms` rides a rate-limited in-band target switch: the milliseconds before the
same switch may be sent again. Exact example (the whole refusal):

```json
{"control":"target","applied":false,"reason":"target_switch_rate_limited",
 "next":{"action":"wait_and_retry","hint":"a target switch may start a new cast on the device; wait a second and send the same switch again","retry_after_ms":1000}}
```

Checked mechanically against the code: the doc line parses as JSON, its `hint` equals the literal
in `serve_viewer_socket`, `action` is `wait_and_retry`, and `retry_after_ms` is `1000`
(`SWITCH_MIN_INTERVAL` = 1 s).

## Gates (from `device/`, toolchain 1.98.1)

- `cargo test -p summrise-console`: 753 passed / 0 failed / 2 ignored - lib 402, main 1, console
  320 (2 ignored), tokens 16, workspace 14, doc-tests 0. Exit 0.
- `cargo fmt -p summrise-console --check`: clean.
- CI's 15-crate clippy line, `--offline --all-targets -- -D warnings`: exit 0.

## Delivery

- One commit on `fix/r41-frames-assert` (this doc included).
- PR: opened from the branch after the commit; the number and the CI/merge state are in the
  delivery report.
