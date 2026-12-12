# L3039 — Bound `tail_events` reads in `device/device/src/store.rs`

Verdict: DONE (see last line)

## Lane setup

- Worktree: `/home/zss/wt-l3039`, branch `fix/store-tail-l3039`, based on `8e3da2aa`
  (main HEAD when the lane started). The worktree did not pre-exist; it was created
  with `git worktree add -b fix/store-tail-l3039 /home/zss/wt-l3039 8e3da2aa`.
- Target dir: `CARGO_TARGET_DIR=/home/zss/.cache/l3039-target` for every cargo run.
- Rules honoured: this lane only, no subagents spawned, no MCP/device tools used.

## Callsite inventory (all `tail_events` callers, before the change)

Production callers — both pass `EVENT_TAIL` (= 10) and need no change:

- `device/device/src/http.rs:2809,2815,2821` — `panel_snapshot` reads
  `tail_events(EVENT_TAIL)`, `tail_update_events("update.", EVENT_TAIL)`,
  `tail_events_with_prefix("forward.", EVENT_TAIL)`.
- `device/device/src/capabilities/state.rs:60,65,71` — `state.get` reads the same
  three tails with `EVENT_TAIL`.

The unbounded point was internal: `tail_events_with_prefix` (old `store.rs:504`)
called `tail_events(usize::MAX)`, materialising the whole `events.jsonl` as a
`Vec<Value>` (`read_to_string` + collect-all + drain) before filtering, no matter
that every caller asked for 10 rows. The only other `usize::MAX` use was a test.

## Change (only `device/device/src/store.rs`, +201/−29)

1. New ceiling `pub const MAX_TAIL_EVENTS: usize = 1_000` beside `EVENT_TAIL`.
   Every bounded reader clamps its `limit` with `limit.min(MAX_TAIL_EVENTS)`, so
   `usize::MAX` (or any over-limit ask) returns the last 1,000 rows, never the log.
2. New private streaming core `read_event_tail(prefix, retain)`: opens the file,
   iterates `BufReader::lines()`, skips blank lines, keeps the non-JSON text
   fallback, applies the optional `event` prefix filter, and retains only the
   last `retain` rows in a `VecDeque` (pop-front past the bound). Memory held is
   O(retained rows), independent of log size; the old whole-file `String` +
   collect-all is gone from every bounded path.
3. Full reads remain possible only through explicit opt-ins:
   `tail_events_all()` and `tail_events_with_prefix_all(prefix)` (`retain = None`),
   `#[allow(dead_code)]`-annotated as named opt-in APIs with no production caller.
   No internal code calls them.
4. `tail_events_with_prefix` no longer calls `tail_events(usize::MAX)`. The
   filter-then-bound ordering is preserved exactly: it streams, filters by
   prefix, and retains the last `limit` matches however far back they sit.

Semantics preservation: for any `limit <= MAX_TAIL_EVENTS` (all production
callers pass 10) the streamed result is identical to the old whole-file result —
same oldest-first order, same prefix-after-filter bound, same text fallback for
legacy lines, same empty-list answer for a missing log, same `StoreError::Io`
on unreadable/invalid-UTF-8 input, and `limit == 0` still yields an empty list.
The single deliberate behaviour change is above the ceiling: an over-limit ask
now returns the last 1,000 rows instead of millions.

## Tests

New (in `store.rs` tests):

- `tail_events_limit_is_clamped_and_all_is_explicit_opt_in` — `MAX+5` rows:
  `tail_events(usize::MAX)` returns exactly `MAX_TAIL_EVENTS` rows starting at
  the 6th row; `MAX+500` clamps the same way; `tail_events(0)` is empty;
  missing log is empty for both bounded and `*_all`; `tail_events_all()` returns
  all `MAX+5` rows.
- `tail_events_with_prefix_bounds_after_filter_without_materialising_all` —
  sparse forward rows separated by 20 update rows each are still found
  (filter-then-bound regression guard for the streaming rewrite);
  over-limit interleaved matches clamp to `MAX_TAIL_EVENTS` in the bounded
  reader and are complete only via `tail_events_with_prefix_all`.

Existing regression tests unchanged and passing, including
`tail_events_with_prefix_filters_and_bounds` (its `tail_events(usize::MAX)`
assertion on a 7-row log still holds under the clamp) and
`update_audit_tail_filters_prefix_and_limit`.

## Verification (exit codes, `CARGO_TARGET_DIR=/home/zss/.cache/l3039-target`)

- `cargo fmt -p summrise-device --check` → exit 0 (formatter run touched only
  `store.rs`).
- `cargo test -p summrise-device store::` → exit 0,
  `test result: ok. 46 passed; 0 failed` (includes the 2 new tests and the
  pre-existing tail/prefix tests above).
- `cargo clippy -p summrise-device --all-targets` → exit 0, no warnings
  (one initial `unnecessary_lazy_evaluations` warning on the new fallback line
  was fixed to `unwrap_or`).

## Diff scope

- `device/device/src/store.rs` — the bounded readers, `MAX_TAIL_EVENTS`, the
  `*_all` opt-ins, and the two new tests. No production caller changed.
- `round18/cont-971672ab/l3039-report.md` — this report.

Committed on `fix/store-tail-l3039`, not pushed.

verdict: DONE
