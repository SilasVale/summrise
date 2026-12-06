/**
 * The `runs.*` wire shapes and the way this console spells them.
 *
 * The exec form (now under Tools) and the history page are two readers of the same three tools, so
 * the shapes and the formatting rules live once, here, instead of being copied into both.
 */

/**
 * `runs.exec`'s answer: the run's outcome and the retained head of each stream.
 *
 * `exit_code` is null both when the timeout killed the process group (`timed_out`) and when the
 * process ended from a signal; the two nulls are different facts and the result panel says which.
 */
export type RunResult = {
  id: string;
  exit_code: number | null;
  timed_out: boolean;
  duration_ms: number;
  stdout: string;
  stderr: string;
  truncated: boolean;
  history_recorded: boolean;
};

/**
 * A freshly accepted run: the device acknowledged the request but has no exit to report.
 * An accept is boot-scoped, so it is never a finished result.
 */
export type RunAccept = { id: string; state: "accepted"; accepted: true };

/** The `runs.status` answer: an observed state and the bounded tail the device retained. */
export type RunStatus = {
  id: string;
  state: "running" | "succeeded" | "failed" | "unknown";
  exit_code: number | null;
  output: string;
  cursor: number;
  next_cursor: number | null;
  truncated: boolean;
  pruned: boolean;
  history_recorded: boolean;
};

/** The closed vocabulary, ordered by honesty; `unknown` is never a success word. */
export type RunState = "accepted" | "running" | "succeeded" | "failed" | "unknown" | "no_such_run";

/** One constant owns the six names, so the parser and the spelling cannot drift apart. */
const RUN_STATES: readonly RunState[] = [
  "accepted",
  "running",
  "succeeded",
  "failed",
  "unknown",
  "no_such_run"
];

const RUN_STATE_SENTENCES: Record<RunState, string> = {
  accepted: "The machine accepted this run; the result is not recorded yet",
  running: "The run is still running",
  succeeded: "The run completed with exit 0",
  failed: "The run failed with a non-zero exit",
  unknown: "The result is not confirmed",
  no_such_run: "No run has that id"
};

const RUN_STATE_CHIPS: Record<RunState, string> = {
  accepted: "chip chip-warn",
  running: "chip chip-warn",
  succeeded: "chip chip-ok",
  failed: "chip chip-bad",
  unknown: "chip chip-warn",
  no_such_run: "chip chip-warn"
};

function isRunObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Read one device answer into the closed vocabulary. Strict: a shape that cannot be fully
 * confirmed becomes `unknown`, never `succeeded`. No coercion, no I/O, no clock.
 */
export function runStateOf(value: unknown): RunState {
  if (!isRunObject(value)) return "unknown";
  if (value.code === "no_such_run") return "no_such_run";
  if (typeof value.id !== "string" || value.id.length === 0) return "unknown";

  const state = value.state;
  if (typeof state !== "string" || !RUN_STATES.includes(state as RunState)) return "unknown";

  if (state === "accepted") return value.accepted === true ? "accepted" : "unknown";
  if (state === "no_such_run") return "no_such_run";
  if (state !== "running" && state !== "succeeded" && state !== "failed" && state !== "unknown") {
    return "unknown";
  }

  const exit = value.exit_code;
  if (exit !== null && !(typeof exit === "number" && Number.isSafeInteger(exit))) return "unknown";
  // A result state with no observed exit would let the fixed copy claim an exit nobody saw.
  if ((state === "succeeded" || state === "failed") && exit === null) return "unknown";
  if (typeof value.output !== "string") return "unknown";
  // The device sends byte offsets as u64 JSON integers, never strings. The window's front is an
  // absolute offset, so a negative cursor is not a page anyone can resume from.
  if (typeof value.cursor !== "number" || !Number.isSafeInteger(value.cursor) || value.cursor < 0) {
    return "unknown";
  }
  if (
    value.next_cursor !== null &&
    !(typeof value.next_cursor === "number" && Number.isSafeInteger(value.next_cursor))
  ) {
    return "unknown";
  }
  if (typeof value.truncated !== "boolean") return "unknown";
  if (typeof value.pruned !== "boolean") return "unknown";
  if (typeof value.history_recorded !== "boolean") return "unknown";
  return state;
}

/** Only an observed result, or the device saying the id does not exist, ends the search. */
export function isTerminalRunState(s: RunState): boolean {
  return s === "succeeded" || s === "failed" || s === "no_such_run";
}

/** Fixed copy: no command, argument, path, secret, output body or invented exit code. */
export function runStateSentence(s: RunState): string {
  return RUN_STATES.includes(s) ? RUN_STATE_SENTENCES[s] : RUN_STATE_SENTENCES.unknown;
}

/** The matching chip: only an observed exit may claim `chip-ok`. */
export function runStateChip(s: RunState): string {
  return RUN_STATES.includes(s) ? RUN_STATE_CHIPS[s] : RUN_STATE_CHIPS.unknown;
}

/**
 * One run as the device's history keeps it: the metadata, and the output only as byte counts.
 *
 * `runs.list` and `runs.get` return this same shape; neither carries stdout or stderr, because the
 * history never stored them.
 */
export type RunRecord = {
  id: string;
  command: string;
  args: string[];
  cwd: string;
  exit_code: number | null;
  timed_out: boolean;
  duration_ms: number;
  started_at_ms: number;
  stdout_bytes: number;
  stderr_bytes: number;
};

/// The rows one history read asks for: `runs.list` defaults to 20 and refuses more than 100.
export const HISTORY_LIMIT = 20;

/// `runs.exec`'s timeout default and ceiling, mirrored from the device so the form states them.
export const DEFAULT_TIMEOUT_MS = 60_000;
export const MAX_TIMEOUT_MS = 600_000;

/** A row's command, shortened for the table; the full line is the button's title and the detail. */
export function shortCommand(line: string): string {
  const one = line.replace(/\s+/g, " ").trim();
  return one.length <= 110 ? one : one.slice(0, 109) + "…";
}

/// A history row's command line: a shell line as it was, or an argv array quoted only where a word
/// would otherwise split. The history does not record whether the shell was used, so this is a
/// readable spelling of the row, not a reconstruction of the request.
export function commandLine(row: RunRecord): string {
  if (row.args.length === 0) return row.command;
  return [row.command, ...row.args]
    .map((part) => (/[\s"']/.test(part) ? JSON.stringify(part) : part))
    .join(" ");
}

/// The exit as one phrase. A timed-out run and a run killed by a signal both have no exit code, and
/// the timeout is the one the page can name.
export function exitSentence(run: { exit_code: number | null; timed_out: boolean }): string {
  if (run.timed_out) return "timed out";
  if (run.exit_code === null) return "no exit status";
  return "exit " + String(run.exit_code);
}

/// The chip that colours the same phrase: 0 is success, any other exit is a failure, and a run with
/// no exit status (a timeout or a signal) is neither.
export function exitChip(run: { exit_code: number | null; timed_out: boolean }): string {
  if (run.timed_out || run.exit_code === null) return "chip chip-warn";
  return "chip " + (run.exit_code === 0 ? "chip-ok" : "chip-bad");
}

/// "42 ms", "1.5 s", "2m 03s" — a duration, read at a glance next to a byte count.
export function spellDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) {
    const seconds = (ms / 1000).toFixed(2).replace(/\.?0+$/, "");
    return `${seconds} s`;
  }
  const seconds = Math.floor(ms / 1000);
  const minutes = Math.floor(seconds / 60);
  return `${minutes}m ${String(seconds % 60).padStart(2, "0")}s`;
}

/// "0 B", "812 B", "4.2 KiB", "1.0 MiB" — the history stores bytes, so the row reports them as such.
/// Binary units, because the rest of the console (a file's size, a process's resident memory) reads
/// the same 1024-based number as KiB/MiB; `KB` over a 1024 divisor was a third name for one quantity.
export function bytes(count: number): string {
  if (count < 1024) return `${count} B`;
  if (count < 1024 * 1024) return `${(count / 1024).toFixed(1)} KiB`;
  return `${(count / (1024 * 1024)).toFixed(1)} MiB`;
}
