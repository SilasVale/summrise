/**
 * The one place the console says what a run answer does *not* prove.
 *
 * These sentences are the client-facing half of the pre-hosted-rollout obligation: an accepted run
 * is boot-scoped and not exit-durable, an unknown answer is never a success or a failure, a replay
 * names the original run and has no exit code, and only `runs.get` holds a finished record. Every
 * string is fixed — no command, argument, run id, host path, token or output body is ever inserted —
 * so no caller can turn a recovery hint into a second output channel or a blind-retry instruction.
 */
import type { RunState } from "./runFormat";

export const RUN_LIMITATIONS = {
  accepted:
    "The device accepted this run in memory for this boot only; the answer is not exit-durable, " +
    "and the result is not recorded until you observe a terminal status or a history row.",
  unknown:
    "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit " +
    "code has been verified. Do not run it again to find out; check the run id instead.",
  replayed:
    "A replay names the original run but carries no exit code; it is not a new result and adds " +
    "no exit fact.",
  finalRecord:
    "A finished record lives in runs.get on this run id; until you see that row, nothing here " +
    "is a durable result."
} as const;

/**
 * The limitation a state still carries, or "" once an observed result needs no caveat.
 *
 * `accepted` and `unknown` are unconfirmed; `no_such_run` has no device row, so the only honest
 * pointer is to the durable record. A `running` answer already says what it is and adds no claim,
 * while `succeeded`/`failed` carry an observed exit and therefore no limitation.
 */
export function runLimitation(s: RunState): string {
  switch (s) {
    case "accepted":
      return RUN_LIMITATIONS.accepted;
    case "unknown":
      return RUN_LIMITATIONS.unknown;
    case "no_such_run":
      return RUN_LIMITATIONS.finalRecord;
    default:
      return "";
  }
}

/**
 * The same limitations, at full length, from the one contract in `device/run-limits/v1.json`.
 *
 * `RUN_LIMITATIONS` above is the short sentence the state chip already carries. These seven are the
 * resolved literals for the files at this base (dedupe=durable512, exit=supervisor,
 * worker=typedRefusal), written as single contiguous lines so the parity gate can compare them
 * byte-for-byte with the Rust declaration. No caller inserts a command, id, path, token, output or
 * exit into them: a caveat is fixed copy, never a second output channel or a retry instruction.
 */
export const RUN_LIMIT_DETAILS = {
  accepted:
    "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row.",
  unknown:
    "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead.",
  replayed:
    "A replay names the original run but carries no exit code; it is not a new result and adds no exit fact.",
  finalRecord:
    "A finished record lives in runs.get on this run id; until you see that row, nothing here is a durable result.",
  dedupe:
    "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects.",
  exit:
    "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone.",
  worker:
    "If the worker thread cannot be created, the device stops the child and refuses the call; no accepted answer is returned without an owning worker."
} as const;

/**
 * The whole fixed caveat a non-terminal state still carries, in one stable order.
 *
 * Observed results (`succeeded`/`failed`) prove their exit and carry no caveat. Every other state
 * gets the same three variant sentences, so a rebase cannot leave one surface less honest than
 * another; `unknown` alone adds the replay sentence, and only the state's own mapping chooses its
 * first sentence. Pure: no clock, network, DOM or interpolation.
 */
export function runLimitDetail(s: RunState): string {
  if (s === "succeeded" || s === "failed") return "";
  const parts: string[] = [];
  if (s === "accepted") parts.push(RUN_LIMIT_DETAILS.accepted);
  else if (s === "unknown") parts.push(RUN_LIMIT_DETAILS.unknown);
  else if (s === "no_such_run") parts.push(RUN_LIMIT_DETAILS.finalRecord);
  if (s === "unknown") parts.push(RUN_LIMIT_DETAILS.replayed);
  parts.push(RUN_LIMIT_DETAILS.dedupe, RUN_LIMIT_DETAILS.exit, RUN_LIMIT_DETAILS.worker);
  return parts.join(" ");
}
