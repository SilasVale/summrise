# Summrise Product

The design record is `docs/superpowers/specs/` and `docs/superpowers/plans/`. The charter for the
current autonomous loop is `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md`; the
daily dispatch record is `docs/superpowers/plans/2026-11-28-*` through `2026-12-14-*`. The
2026-12-10, 2026-12-12 and 2026-12-14 plans are zero-filled on disk and were not committed; they are
recorded as unrecoverable (2026-12-02).

## Session roles

- **The main session is the Task Lead.** It splits work, records write scopes, writes task books,
  dispatches, integrates diffs, runs acceptance and maintains the ledger. It plans and dispatches;
  it does not implement long tasks itself.
- **Subagents are Implementers or Reviewers.** An Implementer is the single writer of one worktree
  (TDD, its own commit and evidence); a Reviewer is read-only over the workspace it reviews.
- Never two writers in one file at once. Parallelism is only for tasks with disjoint write scopes;
  order dependent work with task dependencies.

## Subagent model

Every subagent must be spawned explicitly with `provider=opencode-go-vps`, `model=hy4-flash`,
`reasoning_effort=max`. This is **not** the default — an unconfigured subagent inherits the parent's
model — so pass it on every `subagent` / `subagent_fork` call. `hy4-flash` exposes only the `max`
effort today (verify with `list_subagent_models`).

The rule is recorded in `docs/superpowers/plans/2026-12-01-next-next-workstream.md:213`,
`2026-12-02-next-workstream.md:32`, `2026-12-03-next-workstream.md:31`, and in
`.superpowers/worktrees/device-panel-ai-workspace/.superpowers/sdd/2026-11-30-kiln-compile-plugin-v1/V1-CLOSURE-SUMMARY.md:94-96`.

## The loop

Follow the charter's eight steps: Reconcile → Select → Plan → Implement → Review → Verify → Record →
Continue. Do not wait for the operator between rounds. Each round produces one verifiable advance: at
least one commit or one reviewable blocking evidence, and a ledger entry under
`.superpowers/sdd/roundN/` (`ledger.md` shape). Stop on the charter's conditions: the operator stops
it, the same concrete blocker holds for three consecutive rounds, or the 1000-round cap is reached.

## Cost

The cost discipline in `$DSH_HOME/AGENTS.md` applies: do not re-read files, locate with `grep -n`
then read at most 100 lines, never poll background jobs, and have subagents write evidence to files
instead of messaging each other.
