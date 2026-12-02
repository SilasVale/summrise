/**
 * The one reader of `runs.status`.
 *
 * A status read is bounded: it carries an observed state and a few confirmed booleans, never the
 * retained output, a command, an argument or a path. A refusal, an uncertain transport outcome and
 * a broken answer are three different honest states, each with its own fixed next action. The
 * caller owns the gate and the retry decision; this function makes exactly one call per invocation
 * and never throws.
 */

import { runStateOf, type RunState } from "./runFormat";
import { callTool, ToolError, type Grant } from "./terminal";

export type StatusRead = {
  state: RunState;
  id: string;
  exit_code: number | null;
  truncated: boolean;
  pruned: boolean;
  history_recorded: boolean;
  next_action: string | null;
};

/** Fixed copy, keyed by refusal kind. The device's message text is never reused. */
const NEXT_ACTION = {
  no_such_run: "Check the run history for another id",
  uncertain: "Check again; do not start a new run",
  connection: "Check the connection and retry the status read"
} as const;

/** No confirmed facts: `unknown`, `no_such_run` and `accepted` never carry an exit or a tail flag. */
function emptyRead(id: string, state: RunState, next_action: string | null): StatusRead {
  return { state, id, exit_code: null, truncated: false, pruned: false, history_recorded: false, next_action };
}

/**
 * The one sentence the device sends for this refusal (`runs.rs:3596-3605`). `mcp.rs:835-840` puts it
 * in the first text item and sends no `structuredContent`; the console forwards that unchanged, so
 * `callTool` hands us a `ToolError` whose `message` is this sentence, with `code === null`, the
 * ordinary name `"ToolError"` and `resultData === undefined`. The anchored, case-insensitive,
 * word-bounded match keeps a similar sentence from a different tool — or a longer sentence — from
 * being promoted to a terminal state.
 */
const NO_SUCH_RUN_REFUSAL = /^\s*\bruns\.status:\s*\bno\s+run\s+has\s+that\s+id\b\s*$/i;

/** Only a device refusal for runs.status with the documented sentence names this state. */
function namesNoSuchRun(cause: unknown): boolean {
  return cause instanceof ToolError && cause.fromDevice &&
    NO_SUCH_RUN_REFUSAL.test(cause.message);
}

/** A missing answer never proves the run did not happen; do not offer a fresh start. */
function uncertainTransport(cause: unknown): boolean {
  return cause instanceof ToolError &&
    (cause.delivery === "outcome_unknown" || cause.status === 502 || cause.status === 504);
}

/**
 * Read one status answer into a `StatusRead`. Strict projection: only fields that `runStateOf`
 * has already validated are copied, and `output` is dropped outright. Any failure becomes an
 * honest `unknown` rather than an exception or an empty success.
 */
export async function readRunStatus(grant: Grant, id: string): Promise<StatusRead> {
  try {
    const answer = await callTool(grant, "runs.status", { id }, {});
    const parsed: unknown = JSON.parse(answer);
    // The device binds cursor/next_cursor as u64 JSON numbers; T1's runStateOf owns that contract.
    const state = runStateOf(parsed);
    if (state === "no_such_run") return emptyRead(id, "no_such_run", NEXT_ACTION.no_such_run);
    if (state === "unknown" || state === "accepted") return emptyRead(id, state, null);

    // An observed state. Copy only the three confirmed numeric/boolean facts; never `output`,
    // `command`, `args`, `cwd`, `cursor`, a path or any other device-supplied string.
    const row = parsed as Record<string, unknown>;
    const exit: unknown = row.exit_code;
    return {
      state,
      id,
      exit_code: exit === null || (typeof exit === "number" && Number.isSafeInteger(exit)) ? exit : null,
      truncated: row.truncated === true,
      pruned: row.pruned === true,
      history_recorded: row.history_recorded === true,
      next_action: null
    };
  } catch (cause) {
    if (namesNoSuchRun(cause)) return emptyRead(id, "no_such_run", NEXT_ACTION.no_such_run);
    if (uncertainTransport(cause)) return emptyRead(id, "unknown", NEXT_ACTION.uncertain);
    return emptyRead(id, "unknown", NEXT_ACTION.connection);
  }
}
